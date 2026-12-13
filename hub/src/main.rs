#![cfg_attr(target_os = "windows", windows_subsystem = "windows")]

mod accounts;
mod directory;
mod keyring;
mod launch;
mod skip;

use eframe::egui::{self,Color32,RichText};
use std::{path::PathBuf,sync::mpsc,time::{Duration,Instant}};

#[derive(Clone,PartialEq,serde::Deserialize,serde::Serialize)]
struct Bookmark { url: String, title: String, game: String, #[serde(default)] world: String }

#[derive(serde::Deserialize,serde::Serialize)]
#[serde(default)]
struct Preferences {
    show_empty: bool, refresh_seconds: u32, bookmarks: Vec<Bookmark>, last: Option<Bookmark>,
    #[cfg(not(feature = "nottester"))]
    disable_nag_skip_voice_lines: bool,
}
impl Default for Preferences {
    fn default() -> Self {
        Self { show_empty: false,refresh_seconds: 300,bookmarks: Vec::new(),last: None,
            #[cfg(not(feature = "nottester"))]
            disable_nag_skip_voice_lines: false,
        }
    }
}

enum Reply { Games(Result<Vec<directory::Game>,String>), Servers(u32,Result<Vec<directory::Server>,String>), Joined(Result<Bookmark,String>), Bookmarked(Result<Bookmark,String>) }
struct PendingJoin {
    server: Bookmark, account: launch::Account, since: Instant,
    code: Vec<egui::Key>,
    #[cfg(feature = "nottester")]
    tried_skip: bool,
}

struct Hub {
    preferences: Preferences, games: Vec<directory::Game>, servers: Vec<directory::Server>, selected: Option<u32>, search: String,
    server_search: String, show_bookmarks: bool, connect: bool, address: String,
    add_bookmark: bool, bookmark_name: String, bookmark_url: String, expiry_popup: bool,
    #[cfg(not(feature = "nottester"))]
    nag_joke: Option<Instant>,
    send: mpsc::SyncSender<Reply>, receive: mpsc::Receiver<Reply>, loading_games: bool, loading_servers: Option<u32>,
    last_refresh: Option<Instant>, error: Option<String>, settings: bool, accounts: accounts::Accounts, joining: bool, pending_join: Option<PendingJoin>,
}

fn preferences_path() -> std::io::Result<PathBuf> { Ok(byold::data_dir()?.join("hub.json")) }

impl Hub {
    fn new() -> Self {
        let mut preferences = preferences_path().ok().filter(|p| std::fs::metadata(p).is_ok_and(|m| m.len() <= 65536))
            .and_then(|p| std::fs::read(p).ok()).and_then(|bytes| serde_json::from_slice::<Preferences>(&bytes).ok()).unwrap_or_default();
        preferences.refresh_seconds = preferences.refresh_seconds.clamp(60,900);
        let (send,receive) = mpsc::sync_channel(4);
        Self { preferences,games: Vec::new(),servers: Vec::new(),selected: None,search: String::new(),
            server_search: String::new(),show_bookmarks: false,connect: false,address: String::new(),
            add_bookmark: false,bookmark_name: String::new(),bookmark_url: String::new(),expiry_popup: false,send,receive,
            #[cfg(not(feature = "nottester"))]
            nag_joke: None,
            loading_games: false,loading_servers: None,last_refresh: None,error: None,settings: false,accounts: accounts::Accounts::new(), joining: false, pending_join: None }
    }
    fn save(&mut self) {
        let result = (|| -> std::io::Result<()> {
            let path = preferences_path()?; std::fs::create_dir_all(path.parent().unwrap())?;
            let temporary = path.with_extension(format!("{}.tmp",std::process::id()));
            let mut options = std::fs::OpenOptions::new(); options.write(true).create_new(true);
            #[cfg(unix)] { use std::os::unix::fs::OpenOptionsExt; options.mode(0o600); }
            use std::io::Write;
            let mut file = options.open(&temporary)?; file.write_all(&serde_json::to_vec_pretty(&self.preferences)?)?; file.sync_all()?; drop(file);
            std::fs::rename(temporary,path)
        })();
        if let Err(error) = result { self.error = Some(error.to_string()); }
    }
    fn refresh_games(&mut self, ctx: &egui::Context) {
        if self.loading_games { return; }
        self.loading_games = true; self.last_refresh = Some(Instant::now());
        let send = self.send.clone(); let ctx = ctx.clone();
        std::thread::spawn(move || { let _ = send.send(Reply::Games(directory::fetch_games())); ctx.request_repaint(); });
    }
    fn join(&mut self, server: Bookmark, ctx: &egui::Context) {
        if self.joining { return; }
        let account = match self.accounts.gameplay_credentials() {
            Ok(credentials) => credentials,
            Err(error) => { self.error = Some(error); return; }
        };
        self.error = None;
        if !self.accounts.is_member() {
            self.joining = true;
            self.pending_join = Some(PendingJoin { server, account, since: Instant::now(),
                code: Vec::new(),
                #[cfg(feature = "nottester")]
                tried_skip: false,
            });
            return;
        }
        self.launch(server, account, ctx);
    }
    fn launch(&mut self, server: Bookmark, account: launch::Account, ctx: &egui::Context) {
        self.joining = true;
        let send = self.send.clone(); let ctx = ctx.clone();
        std::thread::spawn(move || {
            let result = launch::start(&server.url, account).map(|endpoint| Bookmark { url: format!("byond://{endpoint}"), ..server }).map_err(|error| error.to_string());
            let _ = send.send(Reply::Joined(result)); ctx.request_repaint();
        });
    }
    fn membership_prompt(&mut self, ctx: &egui::Context) {
        let Some(pending) = self.pending_join.as_mut() else { return };
        let entered = skip::entered(ctx, &mut pending.code);
        #[cfg(feature = "nottester")]
        { pending.tried_skip |= entered; }
        let skip = !cfg!(feature = "nottester") && entered;
        let left = Duration::from_secs(20).saturating_sub(pending.since.elapsed());
        let seconds = left.as_secs_f64().ceil() as u64;
        let mut cancel = false;
        let response = egui::Modal::new(egui::Id::unique("byond-membership")).show(ctx, |ui| {
            ui.set_width(430.0);
            ui.label("Hey, thanks for using BYOLD.");
            ui.add_space(12.0);
            ui.label("You should still support Lummox through BYOND Membership, we rely on his servers and work.");
            ui.add_space(12.0);
            ui.hyperlink_to("Become a BYOND Member", "https://www.byond.com/members/?command=membership_info");
            ui.add_space(12.0);
            ui.label("Supporting BYOND by becoming a member will disable this message.");
            ui.add_space(20.0);
            ui.weak(format!("You'll be directed to the game in {seconds} second(s)."));
            #[cfg(feature = "nottester")]
            if pending.tried_skip {
                ui.add_space(8.0);
                ui.colored_label(Color32::RED, "Unfortunately, only testers get to skip the nag.");
            }
            ui.add_space(8.0);
            cancel = ui.button("Cancel").clicked();
        });
        if cancel || response.should_close() {
            self.pending_join = None;
            self.joining = false;
        } else if skip || left.is_zero() {
            #[cfg(not(feature = "nottester"))]
            if skip && !self.preferences.disable_nag_skip_voice_lines { skip::play(); }
            let pending = self.pending_join.take().expect("pending join");
            self.launch(pending.server, pending.account, ctx); // Come on, it's not that expensive.
        } else {
            ctx.request_repaint_after(Duration::from_millis(100));
        }
    }
    fn bookmark(&mut self, server: Bookmark, ctx: &egui::Context) {
        let send = self.send.clone(); let ctx = ctx.clone();
        std::thread::spawn(move || {
            let result = directory::resolve(&server.url).map(|endpoint| Bookmark { url: format!("byond://{endpoint}"), world: server.url.clone(), ..server })
                .map_err(|error| error.to_string());
            let _ = send.send(Reply::Bookmarked(result)); ctx.request_repaint();
        });
    }
    fn bookmark_dialog(&mut self, ctx: &egui::Context) {
        let mut open = self.add_bookmark;
        egui::Window::new("Add bookmark").open(&mut open).resizable(false).collapsible(false).show(ctx, |ui| {
            ui.label("Name");
            ui.add(egui::TextEdit::singleline(&mut self.bookmark_name).char_limit(128).desired_width(360.0));
            ui.label("BYOND link");
            let link = ui.add(egui::TextEdit::singleline(&mut self.bookmark_url).char_limit(512).hint_text("byond://host:port").desired_width(360.0));
            let entered = link.lost_focus() && ui.input(|input| input.key_pressed(egui::Key::Enter));
            let valid = directory::bookmark_url(&self.bookmark_url);
            if let Err(error) = &valid && !self.bookmark_url.trim().is_empty() {
                ui.colored_label(Color32::LIGHT_RED, error.to_string());
            }
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                let ready = !self.bookmark_name.trim().is_empty() && valid.is_ok();
                if (ui.add_enabled(ready, egui::Button::new("Save")).clicked() || entered && ready)
                    && let Ok(url) = valid {
                    let title = self.bookmark_name.trim().to_owned();
                    match self.preferences.bookmarks.iter_mut().find(|saved| saved.url == url || saved.world == url) {
                        Some(saved) => saved.title = title,
                        None => self.preferences.bookmarks.push(Bookmark { url, title, game: String::new(), world: String::new() }),
                    }
                    self.save();
                    self.show_bookmarks = true;
                    self.add_bookmark = false;
                    self.bookmark_name.clear();
                    self.bookmark_url.clear();
                }
                if ui.button("Cancel").clicked() { self.add_bookmark = false; }
            });
        });
        self.add_bookmark &= open;
    }
    fn select(&mut self, id: u32, ctx: &egui::Context) {
        if self.loading_servers.is_some() { return; }
        self.selected = Some(id); self.servers.clear(); self.loading_servers = Some(id); self.error = None;
        let send = self.send.clone(); let ctx = ctx.clone();
        std::thread::spawn(move || { let _ = send.send(Reply::Servers(id,directory::fetch_servers(id))); ctx.request_repaint(); });
    }
}

impl eframe::App for Hub {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        let left = byold::EXPIRES.map(byold_build_info::remaining);
        if left == Some(0) { return expired(ui); }
        let replies: Vec<_> = self.receive.try_iter().take(4).collect();
        for reply in replies {
            match reply {
                Reply::Games(result) => {
                    self.loading_games = false;
                    match result { Ok(games) => { self.games = games; self.error = None; }, Err(error) => self.error = Some(error) }
                }
                Reply::Joined(result) => {
                    self.joining = false;
                    match result { Ok(server) => { self.preferences.last = Some(server); self.save(); }, Err(error) => self.error = Some(error) }
                }
                Reply::Bookmarked(result) => match result {
                    Ok(server) => {
                        if !self.preferences.bookmarks.iter().any(|saved| saved.url == server.url) { self.preferences.bookmarks.push(server); self.save(); }
                    }
                    Err(error) => self.error = Some(error),
                },
                Reply::Servers(id,result) => {
                    self.loading_servers = None;
                    if self.selected == Some(id) {
                        match result { Ok(servers) => self.servers = servers, Err(error) => self.error = Some(error) }
                    }
                }
            }
        }
        if !self.settings && self.last_refresh.is_none_or(|at| at.elapsed() >= Duration::from_secs(u64::from(self.preferences.refresh_seconds))) { self.refresh_games(&ctx); }
        ctx.request_repaint_after(Duration::from_secs(1));
        egui::Panel::top("hub-header").frame(egui::Frame::new().inner_margin(8)).show(ui,|ui| {
            ui.horizontal(|ui| {
                ui.strong("BYOLD");
                ui.separator();
                ui.weak(byold::version());
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center),|ui| {
                    if ui.button("Settings").clicked() { self.settings = true; }
                    self.accounts.menu(ui);
                    if ui.button("Connect").clicked() { self.connect = true; }
                    if let Some(s) = left {
                        let time = if s >= 86400 { format!("{}d {}h", s / 86400, s / 3600 % 24) }
                            else { format!("{:02}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60) };
                        if ui.button(format!("Expires in {time}")).clicked() { self.expiry_popup = true; }
                    }
                });
            });
        });
        egui::Panel::left("games").default_size(240.0).size_range(160.0_f32..=420.0).resizable(true)
            .frame(egui::Frame::new().inner_margin(8)).show(ui,|ui| {
                egui::Panel::bottom("reference-warning").frame(egui::Frame::new().inner_margin(4)).show(ui,|ui| {
                    ui.add_space(4.0);
                    ui.label(RichText::new("Reference Client").color(Color32::YELLOW));
                    ui.small("Not approved for public servers.");
                });
                ui.horizontal(|ui| {
                    ui.strong("Games");
                    if ui.add_enabled(!self.loading_games,egui::Button::new("Refresh")).clicked() { self.refresh_games(&ctx); }
                    if self.loading_games { ui.spinner(); }
                });
                ui.add(egui::TextEdit::singleline(&mut self.search).hint_text("Search games").desired_width(ui.available_width()));
                ui.separator();
                let search = self.search.to_lowercase(); let mut select = None;
                let list_clip = ui.available_rect_before_wrap().intersect(ui.clip_rect());
                egui::ScrollArea::vertical().auto_shrink([false,false]).show(ui,|ui| {
                    ui.set_clip_rect(ui.clip_rect().intersect(list_clip));
                    for game in self.games.iter().filter(|game| search.is_empty() || game.title.to_lowercase().contains(&search)) {
                        if ui.add_enabled(self.loading_servers.is_none(),egui::Button::selectable(self.selected == Some(game.id),&game.title))
                            .on_hover_text(format!("{} reported players · {} servers",game.players,game.worlds)).clicked() { select = Some(game.id); }
                    }
                });
                if let Some(id) = select { self.select(id,&ctx); }
            });
        let mut join = None;
        let mut toggle = None;
        let can_join = self.accounts.unlocked() && !self.joining;
        egui::CentralPanel::default().frame(egui::Frame::new().inner_margin(12)).show(ui,|ui| {
            if let Some(error) = &self.error { ui.colored_label(Color32::LIGHT_RED,error); ui.separator(); }
            ui.horizontal(|ui| {
                let last = self.preferences.last.clone();
                let replay = ui.add_enabled(can_join && last.is_some(),egui::Button::new("Replay last server"));
                if let Some(last) = last && replay.on_hover_text(format!("{} ({})",last.title,last.game)).clicked() { join = Some(last); }
                ui.toggle_value(&mut self.show_bookmarks,format!("Bookmarks ({})",self.preferences.bookmarks.len()));
            });
            ui.separator();
            let game = self.games.iter().find(|game| self.selected == Some(game.id));
            if self.show_bookmarks {
                ui.horizontal(|ui| {
                    ui.heading("Bookmarks");
                    if ui.button("Add bookmark").clicked() { self.add_bookmark = true; }
                });
                if self.preferences.bookmarks.is_empty() { ui.weak("Bookmark a server with ☆ next to its name."); }
                egui::ScrollArea::vertical().show(ui,|ui| {
                    for bookmark in &self.preferences.bookmarks {
                        ui.push_id(&bookmark.url,|ui| { egui::Frame::new().inner_margin(8).show(ui,|ui| {
                            ui.horizontal(|ui| {
                                ui.strong(&bookmark.title);
                                if ui.small_button("★").on_hover_text("Remove bookmark").clicked() { toggle = Some(bookmark.clone()); }
                            });
                            ui.weak(if bookmark.game.is_empty() { &bookmark.url } else { &bookmark.game });
                            if ui.add_enabled(can_join,egui::Button::new("Join")).clicked() { join = Some(bookmark.clone()); }
                        }); });
                        ui.separator();
                    }
                });
            } else if let Some(game) = game {
                ui.heading(&game.title); ui.label(&game.description);
                let (id, game_title) = (game.id, game.title.clone());
                ui.horizontal(|ui| {
                    if ui.add_enabled(self.loading_servers.is_none(),egui::Button::new("Refresh servers")).clicked() { self.select(id,&ctx); }
                    if self.loading_servers.is_some() { ui.spinner(); }
                    ui.checkbox(&mut self.preferences.show_empty,"Show empty servers");
                });
                ui.add(egui::TextEdit::singleline(&mut self.server_search).hint_text("Search servers").desired_width(ui.available_width()));
                ui.separator();
                let search = self.server_search.to_lowercase();
                let matches = |server: &&directory::Server| search.is_empty()
                    || [&server.title,&server.status,&server.host].iter().any(|text| text.to_lowercase().contains(&search));
                egui::ScrollArea::vertical().show(ui,|ui| {
                    for server in self.servers.iter().filter(|server| self.preferences.show_empty || server.players != 0 || server.guests != 0).filter(matches) {
                        let bookmark = Bookmark { url: server.url.clone(),title: server.title.clone(),game: game_title.clone(),world: String::new() };
                        let saved = self.preferences.bookmarks.iter().any(|saved| saved.url == server.url || saved.world == server.url);
                        ui.push_id(server.id,|ui| { egui::Frame::new().inner_margin(8).show(ui,|ui| {
                            ui.horizontal(|ui| {
                                ui.strong(&server.title);
                                let star = ui.small_button(if saved { "★" } else { "☆" }).on_hover_text(if saved { "Remove bookmark" } else { "Bookmark" });
                                if star.clicked() { toggle = Some(bookmark.clone()); }
                            });
                            ui.horizontal(|ui| {
                                ui.label(format!("{} players",server.players));
                                if server.guests != 0 { ui.weak(format!("{} guests",server.guests)); }
                                if !server.host.is_empty() { ui.weak(format!("Hosted by {}",server.host)); }
                            });
                            ui.label(&server.status);
                            ui.horizontal(|ui| {
                                let label = if self.joining { "Launching…" } else if self.accounts.unlocked() { "Join" } else { "Log in to join" };
                                if ui.add_enabled(can_join,egui::Button::new(label)).clicked() { join = Some(bookmark.clone()); }
                                if ui.small_button("Copy address").on_hover_text(&server.url).clicked() { ctx.copy_text(server.url.clone()); }
                            });
                        }); });
                        ui.separator();
                    }
                    if self.loading_servers.is_none() && self.servers.is_empty() { ui.weak("No servers are listed for this game."); }
                });
            } else {
                ui.heading("Select a game");
                ui.label("Choose a game on the left to view its servers.");
                if self.loading_games { ui.label("Loading the BYOND Central catalogue…"); }
            }
        });
        if let Some(bookmark) = toggle {
            let before = self.preferences.bookmarks.len();
            self.preferences.bookmarks.retain(|saved| saved.url != bookmark.url && saved.world != bookmark.url);
            if self.preferences.bookmarks.len() == before { self.bookmark(bookmark,&ctx); } else { self.save(); }
        }
        let mut connect = self.connect;
        egui::Window::new("Connect").open(&mut connect).resizable(false).collapsible(false).show(&ctx,|ui| {
            let field = ui.add(egui::TextEdit::singleline(&mut self.address).hint_text("byond://host:port").desired_width(260.0));
            let entered = field.lost_focus() && ui.input(|input| input.key_pressed(egui::Key::Enter));
            let valid = byold::address(&self.address);
            if let Err(error) = &valid && !self.address.trim().is_empty() { ui.small(RichText::new(error.to_string()).color(Color32::LIGHT_RED)); }
            let label = if self.accounts.unlocked() { "Join" } else { "Log in to join" };
            if (ui.add_enabled(can_join && valid.is_ok(),egui::Button::new(label)).clicked() || entered && can_join)
                && let Ok(address) = valid {
                join = Some(Bookmark { url: format!("byond://{address}"),title: address,game: String::new(),world: String::new() });
                self.connect = false;
            }
        });
        self.connect &= connect;
        if let Some(bookmark) = join { self.join(bookmark,&ctx); }
        #[cfg(not(feature = "nottester"))]
        let mut save = false;
        egui::Window::new("Settings").open(&mut self.settings).resizable(false).show(&ctx,|ui| {
            ui.add(egui::Slider::new(&mut self.preferences.refresh_seconds,60..=900).text("Refresh interval (seconds)"));
            #[cfg(not(feature = "nottester"))]
            {
                let joking = self.nag_joke.filter(|at| at.elapsed() < Duration::from_secs(1));
                let label = if let Some(at) = joking {
                    ctx.request_repaint_after(Duration::from_secs(1).saturating_sub(at.elapsed()));
                    RichText::new("You're no fun.").color(Color32::RED)
                } else {
                    RichText::new("Disable nag-skip voice lines")
                };
                if ui.checkbox(&mut self.preferences.disable_nag_skip_voice_lines, label).changed() {
                    self.nag_joke = self.preferences.disable_nag_skip_voice_lines.then(Instant::now);
                    save = true;
                    ctx.request_repaint();
                }
            }
            ui.weak(byold::data_dir().map_or_else(|e| e.to_string(),|path| path.display().to_string()));
        });
        #[cfg(not(feature = "nottester"))]
        if save { self.save(); }
        self.accounts.ui(&ctx);
        self.bookmark_dialog(&ctx);
        self.membership_prompt(&ctx);
        if self.expiry_popup {
            let response = egui::Modal::new(egui::Id::unique("build-expiry")).show(&ctx, |ui| {
                ui.set_width(430.0);
                ui.label("As you are using an unfinished and supportless build, to prevent issues this build will cease to function when the time elapsed ends.");
                ui.add_space(12.0);
                ui.label("If you want to keep using NC afterwards, either:");
                ui.label("- Join the tester team\n- Get good and patch out the check yourself (Using an LLM is cheating >:/)\n- Download a new build before the current one expires");
                ui.add_space(12.0);
                ui.label("Full releases of the client when ready for public use will not expire.");
                ui.add_space(12.0);
                ui.button("OK").clicked()
            });
            self.expiry_popup = !(response.inner || response.should_close());
        }
    }
    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) { self.save(); }
}

fn expired(ui: &mut egui::Ui) {
    byold_ui::startup_error(ui, byold_build_info::EXPIRED_TITLE, byold_build_info::EXPIRED);
}

fn main() -> eframe::Result {
    if std::env::args().nth(1).as_deref() == Some("--build-info") {
        byold::build_info().print();
        return Ok(());
    }
    if byold::EXPIRES.is_some_and(|at| byold_build_info::remaining(at) == 0) {
        eprintln!("{}", byold_build_info::EXPIRED);
        struct Expired;
        impl eframe::App for Expired {
            fn ui(&mut self, ui: &mut egui::Ui, _: &mut eframe::Frame) { expired(ui); }
        }
        return eframe::run_native(byold_build_info::EXPIRED_TITLE, eframe::NativeOptions {
            viewport: egui::ViewportBuilder::default().with_inner_size(byold_ui::EXPIRY_WINDOW_SIZE).with_resizable(false), ..Default::default()
        }, Box::new(|_| Ok(Box::new(Expired))));
    }
    if std::env::args().any(|arg| arg == "--list") {
        match directory::fetch_games() {
            Ok(games) => { for game in games { println!("{}\t{}\t{}",game.id,game.path,game.title); } }
            Err(error) => { eprintln!("{error}"); std::process::exit(1); }
        }
        return Ok(());
    }
    eframe::run_native("BYOLD",eframe::NativeOptions { viewport: egui::ViewportBuilder::default().with_inner_size([960.0,620.0]).with_min_inner_size([640.0,420.0]),..Default::default() },
        Box::new(|cc| { cc.egui_ctx.set_visuals(egui::Visuals::dark()); Ok(Box::new(Hub::new())) }))
}
