use wire::hub::auth::{self, Identity, Secret};
use eframe::egui;
use serde::{Deserialize, Serialize};
use std::{io::{self, Read, Write}, path::PathBuf, sync::mpsc};
use zeroize::Zeroizing;

const LIMIT: u64 = 2 * 1024 * 1024;

#[derive(Default, Deserialize, Serialize)]
#[serde(default)]
struct Store {
    accounts: Vec<Saved>,
    last: Option<String>,
}

#[derive(Clone, Deserialize, Serialize)]
struct Saved {
    name: String,
    key: Option<String>,
    #[serde(default)]
    password_saved: bool,
}

fn path() -> io::Result<PathBuf> { Ok(byold::data_dir()?.join("accounts.json")) }

fn account_row(ui: &mut egui::Ui, name: &str, unlocked: bool, selected: bool, member: bool) -> egui::Response {
    let icon = egui::Atom::custom(egui::IdSalt::new(("account-lock", name)), egui::vec2(if member { 40.0 } else { 20.0 }, 18.0));
    let output = egui::Button::selectable(selected, name).right_text(icon)
        .min_size(egui::vec2(200.0, 0.0)).atom_ui(ui);
    let color = if selected { ui.visuals().selection.stroke.color } else { ui.style().interact(&output.response).fg_stroke.color };
    for (_, rect) in output.custom_rects() {
        if member {
            account_icon(ui, egui::Rect::from_min_size(rect.min, egui::vec2(20.0, 18.0)), "star", egui::Color32::from_rgb(255, 208, 72));
        }
        let lock = egui::Rect::from_min_size(egui::pos2(rect.right() - 20.0, rect.top()), egui::vec2(20.0, 18.0));
        account_icon(ui, lock, if unlocked { "open" } else { "closed" }, color);
    }
    output.response
}

fn account_icon(ui: &egui::Ui, rect: egui::Rect, kind: &str, color: egui::Color32) {
    let id = egui::Id::unique(("lucide-account-icon", kind));
    let cached = ui.ctx().data(|data| data.get_temp::<egui::TextureHandle>(id));
    let texture = cached.unwrap_or_else(|| {
        let bytes: &[u8] = match kind {
            "star" => include_bytes!("../ui/star.png"),
            "open" => include_bytes!("../ui/lock-keyhole-open.png"),
            _ => include_bytes!("../ui/lock-keyhole.png"),
        };
        let image = image::load_from_memory(bytes).expect("bundled Lucide icon").into_rgba8();
        let image = egui::ColorImage::from_rgba_unmultiplied([image.width() as usize, image.height() as usize], image.as_raw());
        let texture = ui.ctx().load_texture(format!("lucide-account-{kind}"), image, egui::TextureOptions::LINEAR);
        ui.ctx().data_mut(|data| data.insert_temp(id, texture.clone()));
        texture
    });
    ui.painter().image(texture.id(), egui::Rect::from_center_size(rect.center(), egui::vec2(16.0, 16.0)),
        egui::Rect::from_min_max(egui::Pos2::ZERO, egui::pos2(1.0, 1.0)), color);
}

impl Store {
    fn load() -> io::Result<Self> { Self::read_from(path()?) }

    fn read_from(path: PathBuf) -> io::Result<Self> {
        let store = match std::fs::symlink_metadata(&path) {
            Ok(metadata) => {
                #[cfg(unix)] {
                    use std::os::unix::fs::PermissionsExt;
                    if metadata.permissions().mode() & 0o077 != 0 {
                        return Err(io::Error::other("The account-store file must be private (permissions 0600)."));
                    }
                }
                if !metadata.is_file() || metadata.len() > LIMIT {
                    return Err(io::Error::other("Invalid account-store file or size."));
                }
                let mut bytes = Zeroizing::new(Vec::new());
                std::fs::File::open(path)?.take(LIMIT + 1).read_to_end(&mut bytes)?;
                if bytes.len() as u64 > LIMIT { return Err(io::Error::other("Account store exceeds limit.")); }
                serde_json::from_slice::<Self>(&bytes).map_err(|_| io::Error::other("Cannot decode the account store."))?
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => Self::default(),
            Err(error) => return Err(error),
        };
        if store.accounts.len() > 16 || store.accounts.iter().any(|account| account.name.is_empty() || account.name.len() > 30
            || !account.name.is_ascii() || account.name.chars().any(char::is_control)
            || account.key.as_ref().is_some_and(|key| key.len() > 65536)) {
            return Err(io::Error::other("Invalid saved account data."));
        }
        Ok(store)
    }

    fn save(&self) -> io::Result<()> { self.write_to(path()?) }

    fn write_to(&self, path: PathBuf) -> io::Result<()> {
        std::fs::create_dir_all(path.parent().unwrap())?;
        let bytes = Zeroizing::new(serde_json::to_vec_pretty(self)?);
        if bytes.len() as u64 > LIMIT { return Err(io::Error::other("Account store exceeds limit.")); }
        let temporary = path.with_extension(format!("{}.tmp", std::process::id()));
        let mut options = std::fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)] {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let mut file = options.open(&temporary)?;
        let result = (|| { file.write_all(&bytes)?; file.sync_all()?; drop(file); std::fs::rename(&temporary, &path) })();
        if result.is_err() { let _ = std::fs::remove_file(temporary); }
        result
    }
}

struct Login {
    identity: Identity,
    key: Secret,
    remember: bool,
    password_saved: bool,
    password: Option<Secret>,
}

enum Reply { Login(Result<Login, String>), Removed(Result<Secret, String>) }

fn save_password(mut login: Login) -> Login {
    if let Some(password) = &login.password {
        login.password_saved = crate::keyring::request(&login.identity.name, crate::keyring::Action::Save(password)).is_ok();
        if login.password_saved { login.password = None; }
    }
    login
}

fn login(name: String, password: Secret, cached: Option<String>, remember: bool, save: bool) -> Result<Login, String> {
    let password = if password.is_empty() { crate::keyring::request(&name, crate::keyring::Action::Load)? } else { password };
    let keys = auth::password_keys(&password).map_err(|error| error.to_string())?;
    let cached = cached.and_then(|key| auth::unlock(&key, &name, &keys).ok().map(|identity| (identity, Secret::new(key))));
    let (identity, key) = if let Some(cached) = cached { cached } else {
        let key = auth::fetch_key(&name, &keys, &nc_launch::device_identity()).map_err(|error| error.to_string())?;
        let identity = auth::unlock(&key, &name, &keys).map_err(|error| error.to_string())?;
        (identity, key)
    };
    Ok(save_password(Login { identity, key, remember, password_saved: false, password: save.then_some(password) }))
}

pub struct Accounts {
    store: Option<Store>,
    sessions: Vec<Identity>,
    active: Option<usize>,
    open: bool,
    name: String,
    password: Secret,
    remember: bool,
    save_password: bool,
    auto_login: bool,
    keyring_warning: Option<Login>,
    pending: bool,
    error: Option<String>,
    send: mpsc::SyncSender<Reply>,
    receive: mpsc::Receiver<Reply>,
}

impl Accounts {
    pub fn new() -> Self {
        let (store, error) = match Store::load() {
            Ok(store) => (Some(store), None),
            Err(error) => (None, Some(error.to_string())),
        };
        let last = store.as_ref().and_then(|store| store.accounts.iter()
            .find(|saved| saved.password_saved && store.last.as_ref().is_some_and(|last| auth::equivalent(&saved.name, last))))
            .map(|saved| saved.name.clone());
        let auto = last.is_some();
        let (send, receive) = mpsc::sync_channel(1);
        Self { store, sessions: Vec::new(), active: None, open: false, name: last.unwrap_or_default(), password: Secret::default(),
            remember: auto, save_password: auto, auto_login: auto, keyring_warning: None, pending: false, error, send, receive }
    }

    pub fn unlocked(&self) -> bool { self.active.is_some() }

    pub fn is_member(&self) -> bool {
        self.active.and_then(|index| self.sessions.get(index)).is_some_and(Identity::is_member)
    }

    pub fn gameplay_credentials(&self) -> Result<crate::launch::Account, String> {
        let identity = self.active.and_then(|index| self.sessions.get(index)).ok_or("Log in before joining a server.")?;
        Ok(crate::launch::Account {
            name: identity.name.clone(),
            identity: nc_launch::device_identity(), key: nc_launch::Secret::new(identity.gameplay_key.to_vec()),
            account_id: identity.user_id, account_key: nc_launch::Secret::new(identity.key_id),
            passport: nc_launch::Secret::new(identity.certificate.as_ref().map_or_else(Vec::new, |passport| passport.to_vec())),
        })
    }

    fn remove_password(&mut self, name: String, ctx: &egui::Context) {
        self.pending = true;
        let send = self.send.clone(); let ctx = ctx.clone();
        std::thread::spawn(move || {
            let result = crate::keyring::request(&name, crate::keyring::Action::Forget);
            let _ = send.send(Reply::Removed(result)); ctx.request_repaint();
        });
    }

    fn finish(&mut self, login: Login) {
        let name = login.identity.name.clone();
        if let Some(index) = self.sessions.iter().position(|session| auth::equivalent(&session.name, &name)) { self.sessions.remove(index); }
        self.sessions.push(login.identity);
        self.active = Some(self.sessions.len() - 1);
        if let Some(store) = &mut self.store {
            store.accounts.retain(|saved| !auth::equivalent(&saved.name, &name));
            store.last = Some(name.clone());
            if login.remember { store.accounts.push(Saved { name, key: Some(login.key.to_string()), password_saved: login.password_saved }); }
        }
        self.error = None;
        self.persist();
        if self.error.is_none() { self.open = false; }
    }

    fn persist(&mut self) {
        if let Some(store) = &self.store
            && let Err(error) = store.save() {
            self.error = Some(format!("Could not save accounts: {error}"));
        }
    }

    pub fn menu(&mut self, ui: &mut egui::Ui) {
        let label = self.active.map_or_else(|| "Account".to_owned(), |index| self.sessions[index].name.clone());
        let mut unlock = None;
        let mut forget = None;
        let mut switched = false;
        ui.menu_button(label, |ui| {
            if self.pending { ui.label("Logging in…"); return; }
            if self.active.is_none() { ui.weak("Not signed in"); ui.separator(); }
            let mut has_accounts = false;
            for (index, session) in self.sessions.iter().enumerate() {
                has_accounts = true;
                let response = account_row(ui, &session.name, true, self.active == Some(index), session.is_member());
                if response.clicked() {
                    self.active = Some(index);
                    if let Some(store) = &mut self.store { store.last = Some(session.name.clone()); }
                    switched = true;
                    ui.close();
                }
                if cfg!(debug_assertions) {
                    response.on_hover_text(format!("Account {}\nCrypt level {} · flags {}\nCertificate: {} bytes · credential present: {}",
                        session.user_id, session.level, session.flags, session.certificate.as_ref().map_or(0, |certificate| certificate.len()), !session.password_key.is_empty()));
                }
            }
            if let Some(store) = &self.store {
                for saved in &store.accounts {
                    if self.sessions.iter().any(|session| auth::equivalent(&session.name, &saved.name)) { continue; }
                    has_accounts = true;
                    let response = account_row(ui, &saved.name, false, false, false);
                    if response.clicked() { unlock = Some(saved.name.clone()); ui.close(); }
                    response.on_hover_text("Password required").context_menu(|ui| {
                        if ui.button("Forget account").clicked() { forget = Some(saved.name.clone()); ui.close(); }
                    });
                }
            }
            if has_accounts { ui.separator(); }
            if ui.add_enabled(!self.pending, egui::Button::new("Log into an account…")).clicked() { unlock = Some(String::new()); ui.close(); }
            if let Some(index) = self.active
                && ui.button("Forget account").clicked() {
                forget = Some(self.sessions[index].name.clone()); ui.close();
            }
        });
        if switched { self.persist(); }
        if let Some(name) = forget {
            let saved_password = self.store.as_ref().is_some_and(|store| store.accounts.iter().any(|saved| auth::equivalent(&saved.name, &name) && saved.password_saved));
            if saved_password { self.remove_password(name.clone(), ui.ctx()); }
            let active = self.active.map(|index| self.sessions[index].name.clone());
            self.sessions.retain(|identity| !auth::equivalent(&identity.name, &name));
            if let Some(store) = &mut self.store { store.accounts.retain(|saved| !auth::equivalent(&saved.name, &name)); }
            self.active = active.and_then(|name| self.sessions.iter().position(|identity| auth::equivalent(&identity.name, &name)));
            self.persist();
        }
        if let Some(name) = unlock {
            self.remember = self.store.as_ref().is_some_and(|store| store.accounts.iter().any(|saved| auth::equivalent(&saved.name, &name)));
            self.save_password = self.store.as_ref().is_some_and(|store| store.accounts.iter().any(|saved| auth::equivalent(&saved.name, &name) && saved.password_saved));
            self.auto_login = self.save_password;
            self.name = name;
            self.password = Secret::default();
            self.open = !self.auto_login;
        }
    }

    pub fn ui(&mut self, ctx: &egui::Context) {
        if self.pending { ctx.request_repaint_after(std::time::Duration::from_millis(100)); }
        if let Ok(reply) = self.receive.try_recv() {
            self.pending = false;
            match reply {
                Reply::Login(Ok(login)) if login.password.is_some() => self.keyring_warning = Some(login),
                Reply::Login(Ok(login)) => {
                    let stale_password = !login.password_saved && self.store.as_ref().is_some_and(|store| store.accounts.iter().any(|saved|
                        auth::equivalent(&saved.name, &login.identity.name) && saved.password_saved));
                    if stale_password { self.remove_password(login.identity.name.clone(), ctx); }
                    self.finish(login);
                }
                Reply::Login(Err(error)) | Reply::Removed(Err(error)) => { self.error = Some(error); self.open = true; }
                Reply::Removed(Ok(_)) => {}
            }
        }
        if self.keyring_warning.is_some() {
            let mut choice = None;
            byold_ui::warning(ctx, egui::Id::unique("missing-keyring"), "No Keyring Detected", byold_ui::YELLOW,
                byold_ui::Icon::Warning, &mut None, |ui| {
                ui.label("It appears you do not have a password keyring installed, or it is not unlocked. Would you like to save your account without your password?");
                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    if ui.button("Retry").clicked() { choice = Some(0); }
                    if ui.button("Yes").clicked() { choice = Some(1); }
                    if ui.button("No").clicked() { choice = Some(2); }
                });
            });
            if let Some(choice) = choice {
                let mut login = self.keyring_warning.take().unwrap();
                match choice {
                    0 => {
                        self.pending = true;
                        let send = self.send.clone(); let ctx = ctx.clone();
                        std::thread::spawn(move || { let _ = send.send(Reply::Login(Ok(save_password(login)))); ctx.request_repaint(); });
                    }
                    1 => {
                        let stale_password = self.store.as_ref().is_some_and(|store| store.accounts.iter().any(|saved|
                            auth::equivalent(&saved.name, &login.identity.name) && saved.password_saved));
                        if stale_password { self.remove_password(login.identity.name.clone(), ctx); }
                        login.password = None; self.save_password = false; self.finish(login);
                    }
                    _ => { self.open = true; }
                }
            }
            return;
        }
        if !self.open && !self.auto_login { return; }
        let mut submit = std::mem::take(&mut self.auto_login);
        if self.open { egui::Modal::new(egui::Id::unique("accounts")).show(ctx, |ui| {
            ui.set_max_width(460.0);
            ui.heading("Log In");
            ui.add_enabled_ui(!self.pending, |ui| {
                ui.label("Account name");
                ui.add(egui::TextEdit::singleline(&mut self.name).char_limit(30));
                ui.label("Password");
                let mut output = egui::TextEdit::singleline(&mut *self.password).password(true).char_limit(256).show(ui);
                output.state.clear_undoer();
                output.state.store(ctx, output.response.id);
                ui.checkbox(&mut self.remember, "Save Account");
                if !self.remember { self.save_password = false; }
                ui.add_enabled(self.remember, egui::Checkbox::new(&mut self.save_password, "Save Password"));
                ui.small(if self.save_password { "Password stored in your desktop keyring." } else { "Password required after restarting BYOLD." });
                ui.add_space(6.0);
                if let Some(error) = &self.error { ui.colored_label(egui::Color32::LIGHT_RED, error); }
                ui.horizontal(|ui| {
                    let room = self.store.as_ref().is_some_and(|store| !self.remember || store.accounts.len() < 16 || store.accounts.iter().any(|saved| auth::equivalent(&saved.name, &self.name)));
                    if ui.add_enabled(room && !self.name.trim().is_empty() && !self.password.is_empty(), egui::Button::new("Log in")).clicked() { submit = true; }
                    if ui.button("Cancel").clicked() { self.password = Secret::default(); self.open = false; }
                });
            });
            if self.pending { ui.horizontal(|ui| { ui.spinner(); ui.label("Requesting and unlocking the account key…"); }); }
        }); }
        if submit && let Some(store) = &self.store {
            let name = self.name.trim().to_owned();
            let password = std::mem::take(&mut self.password);
            let cached = store.accounts.iter().find(|saved| auth::equivalent(&saved.name, &name)).and_then(|saved| saved.key.clone());
            let remember = self.remember;
            let save_password = self.save_password;
            self.pending = true;
            self.error = None;
            let send = self.send.clone();
            let ctx = ctx.clone();
            std::thread::spawn(move || { let _ = send.send(Reply::Login(login(name, password, cached, remember, save_password))); ctx.request_repaint(); });
        }
    }
}

