#![cfg_attr(target_os = "windows", windows_subsystem = "windows")]

#[cfg(any(feature = "online", not(feature = "offline")))]
compile_error!("Only Full/Offline mode is implemented. Build with the offline feature, without online.");

mod install;
mod shortcut;
mod warning_ui;
mod warnings;
mod fonts;
mod font_download;
mod processes;

use byold::{Installed, Manifest, Variation};
use eframe::egui::{self, Color32, RichText};
use std::{collections::VecDeque, path::PathBuf, sync::mpsc, time::{Duration,Instant}};

enum Event { Progress(f32,String), Finished(Result<(Installed,Option<String>),String>) }

enum Icon { Back, Downloads, Star(bool), Delete }

fn icon_button(ui: &mut egui::Ui,icon: Icon,label: &str,enabled: bool) -> egui::Response {
    let (rect,response) = ui.allocate_exact_size(egui::vec2(30.0,30.0),egui::Sense::click());
    let style = ui.style().interact(&response);
    let color = if enabled { style.fg_stroke.color } else { ui.visuals().weak_text_color() };
    ui.painter().rect_filled(rect,4,if response.hovered() && enabled { style.bg_fill } else { ui.visuals().faint_bg_color });
    let center = rect.center(); let stroke = egui::Stroke::new(1.8_f32,color);
    let line = |points: &[[f32;2]]| ui.painter().add(egui::Shape::line(points.iter().map(|p| center+egui::vec2(p[0],p[1])).collect(),stroke));
    match icon {
        Icon::Back => { line(&[[2.0,-7.0],[-5.0,0.0],[2.0,7.0]]); }
        Icon::Delete => { line(&[[-5.0,-5.0],[5.0,5.0]]); line(&[[5.0,-5.0],[-5.0,5.0]]); }
        Icon::Downloads => { line(&[[0.0,-8.0],[0.0,3.0]]); line(&[[-4.0,-1.0],[0.0,3.0],[4.0,-1.0]]); line(&[[-8.0,3.0],[-8.0,8.0],[8.0,8.0],[8.0,3.0]]); }
        Icon::Star(selected) => {
            let points: Vec<_> = (0..10).map(|i| {
                let angle = i as f32*std::f32::consts::PI/5.0-std::f32::consts::FRAC_PI_2;
                let radius = if i%2 == 0 { 9.0 } else { 4.0 };
                center+egui::vec2(angle.cos()*radius,angle.sin()*radius)
            }).collect();
            let color = if selected { Color32::from_rgb(245,197,71) } else { color };
            ui.painter().add(egui::Shape::Path(egui::epaint::PathShape { points,closed: true,fill: Color32::TRANSPARENT,stroke: egui::Stroke::new(1.8_f32,color).into() }));
        }
    }
    response.on_hover_text(label)
}

fn title(ui: &mut egui::Ui,text: &str,width: f32,size: f32) {
    let (rect,_) = ui.allocate_exact_size(egui::vec2(width.max(0.0),30.0),egui::Sense::hover());
    ui.painter().text(rect.left_center(),egui::Align2::LEFT_CENTER,text,egui::FontId::proportional(size),ui.visuals().text_color());
}

fn divider(ui: &mut egui::Ui) {
    let (rect,_) = ui.allocate_exact_size(egui::vec2(ui.available_width(),8.0),egui::Sense::hover());
    ui.painter().line_segment([rect.left_center(),rect.right_center()],egui::Stroke::new(2.0_f32,Color32::from_gray(100)));
}

struct Installer {
    bundle: Result<Manifest,String>, folder: String, installed: Option<Installed>, shortcut: bool, start_menu: bool, uninstall_old: bool,
    progress: f32, status: String, worker: Option<mpsc::Receiver<Event>>, error: Option<String>,
    warnings: VecDeque<warnings::Warning>, success_until: Option<Instant>, debug_icon: Option<egui::TextureHandle>,
    show_versions: bool, versions: Result<Vec<Installed>,String>, delete: Option<Installed>, welcome: Option<PathBuf>,
}

impl Installer {
    fn new() -> Self {
        let folder = install::default_folder(); let installed = Installed::load(&folder).ok();
        Self { bundle: install::bundled_manifest(), folder: folder.to_string_lossy().into(), installed, shortcut: false, start_menu: cfg!(windows), uninstall_old: false,
            progress: 0.0, status: "Ready".into(), worker: None, error: None, warnings: VecDeque::new(), success_until: None, debug_icon: None, show_versions: false, versions: Ok(Vec::new()), delete: None, welcome: None }
    }
    fn refresh(&mut self) {
        let root = PathBuf::from(&self.folder);
        self.installed = Installed::load(&root).ok();
        if self.show_versions { self.versions = install::installed_versions(&root).map_err(|error| error.to_string()); }
    }
    fn versions_ui(&mut self,ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            if icon_button(ui,Icon::Back,"Back",true).clicked() { self.show_versions = false; }
            title(ui,"Installed Versions",ui.available_width(),20.0);
        });
        divider(ui);
        ui.add_space(4.0);
        let mut activate = None;
        let mut delete_now = None;
        match &self.versions {
            Err(error) => { ui.colored_label(Color32::LIGHT_RED,error); }
            Ok(versions) if versions.is_empty() => { ui.label("No installed NC versions found in this folder."); }
            Ok(versions) => {
                egui::ScrollArea::vertical().show(ui,|ui| {
                    for version in versions {
                        let current = self.installed.as_ref().is_some_and(|installed| installed.directory == version.directory);
                        ui.group(|ui| {
                            ui.set_width(ui.available_width());
                            ui.horizontal(|ui| {
                                ui.set_height(34.0);
                                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center),|ui| {
                                    if icon_button(ui,Icon::Delete,if current { "Select another current version before deleting" } else { "Delete version" },!current).clicked() && !current {
                                        if ui.input(|input| input.modifiers.shift) { delete_now = Some(version.directory.clone()); }
                                        else { self.delete = Some(version.clone()); }
                                    }
                                    if icon_button(ui,Icon::Star(current),if current { "Current version" } else { "Make current" },true).clicked() { activate = Some(version.directory.clone()); }
                                    ui.with_layout(egui::Layout::left_to_right(egui::Align::Center),|ui| { title(ui,&version.manifest.client_version,ui.available_width(),18.0); });
                                });
                            });
                            ui.label(format!("Build: {} · {}",version.manifest.build,version.manifest.architecture));
                            ui.small(&version.directory);
                        });
                    }
                });
            }
        }
        if let Some(directory) = delete_now {
            if let Err(error) = install::delete_version(&PathBuf::from(&self.folder),&directory) { self.error = Some(error.to_string()); }
            self.refresh();
        }
        if let Some(directory) = activate {
            if let Err(error) = install::activate_version(&PathBuf::from(&self.folder),&directory) { self.error = Some(error.to_string()); }
            self.refresh();
        }
    }
    fn prepare(&mut self, skip: bool) {
        let Ok(bundle) = &self.bundle else { return; };
        self.warnings.clear();
        if let Some(expires) = bundle.client_build.as_ref().and_then(|build| build.expires) {
            self.warnings.push_back(warnings::Warning::NotTester(expires));
        }
        if !skip {
            if bundle.variation == Variation::Reference { self.warnings.push_back(warnings::Warning::Reference); }
            if bundle.debug { self.warnings.push_back(warnings::Warning::Debug); }
            if bundle.tracy { self.warnings.push_back(warnings::Warning::Tracy); }
        }
        // windows ships these fonts already, and only the linux client reads the shared fonts folder
        if cfg!(target_os = "linux") && !fonts::available(&PathBuf::from(&self.folder).join("fonts")) {
            self.warnings.push_back(warnings::Warning::Fonts);
        }
        if self.warnings.is_empty() { self.start(fonts::Source::None); }
    }
    fn start(&mut self, fonts: fonts::Source) {
        let root = PathBuf::from(&self.folder); let shortcut = self.shortcut; let start_menu = self.start_menu; let uninstall_old = self.uninstall_old;
        let (send,receive) = mpsc::sync_channel(8); self.worker = Some(receive); self.progress = 0.0; self.status = "Installing".into();
        std::thread::spawn(move || {
            let progress = |value,status: &str| { let _ = send.try_send(Event::Progress(value,status.chars().take(256).collect())); };
            let result = (|| {
                let downloading = matches!(fonts,fonts::Source::Download);
                let folder = match fonts {
                    fonts::Source::Download => Some(font_download::download(|p,s| progress(p*0.4,s))?),
                    fonts::Source::Folder(path) => Some(path),
                    fonts::Source::None => None,
                };
                install::update(install::BUNDLE,&root,shortcut,start_menu,folder.as_deref(),uninstall_old,|p,s| progress(if downloading { 0.4+p*0.6 } else { p },s))
            })().map_err(|e: std::io::Error| e.to_string());
            let _ = send.send(Event::Finished(result));
        });
    }
}

impl eframe::App for Installer {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let mut events = Vec::new(); let mut disconnected = false;
        if let Some(receive) = &self.worker {
            for _ in 0..16 {
                match receive.try_recv() {
                    Ok(event) => events.push(event),
                    Err(mpsc::TryRecvError::Empty) => break,
                    Err(mpsc::TryRecvError::Disconnected) => { disconnected = true; break; }
                }
            }
        }
        for event in events {
            match event {
                Event::Progress(progress,status) => { self.progress = progress; self.status = status; }
                Event::Finished(result) => {
                    self.worker = None; self.refresh();
                    match result {
                        Ok((_,notice)) => {
                            self.progress = 1.0; self.status = "Installed".into(); self.success_until = Some(Instant::now()+Duration::from_secs(1));
                            self.error = notice;
                            let root = PathBuf::from(&self.folder);
                            match install::first_install_notice(&root) {
                                Ok(true) => self.welcome = Some(root),
                                Ok(false) => {},
                                Err(error) => self.error = Some(format!("BYOLD was installed, but recording the welcome popup failed: {error}")),
                            }
                        }
                        Err(error) => { self.status = "Installation failed".into(); self.error = Some(error); }
                    }
                }
            }
        }
        if disconnected && self.worker.is_some() {
            self.worker = None; self.status = "Installation failed".into(); self.error = Some("Installation worker stopped unexpectedly.".into()); self.refresh();
        }
        let ctx = ui.ctx().clone();
        if self.success_until.is_some_and(|until| Instant::now() >= until) { self.success_until = None; }
        let busy = self.worker.is_some();
        if busy || self.success_until.is_some() { ctx.request_repaint_after(Duration::from_millis(33)); }
        if !self.show_versions { egui::Panel::bottom("install-progress").exact_size(32.0)
            .frame(egui::Frame::side_top_panel(ui.style()).inner_margin(6)).show(ui,|ui| {
                if self.status != "Ready" {
                    ui.with_layout(egui::Layout::left_to_right(egui::Align::Center),|ui| {
                        ui.add(egui::ProgressBar::new(self.progress).show_percentage().text(&self.status)
                            .desired_width(ui.available_width()).desired_height(20.0));
                    });
                }
            }); }
        egui::CentralPanel::default().show(ui,|ui| {
            if self.show_versions { self.versions_ui(ui); return; }
            ui.horizontal(|ui| {
                title(ui,"Install BYOLD",ui.available_width()-38.0,20.0);
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center),|ui| {
                    if icon_button(ui,Icon::Downloads,"Installed Versions",!busy).clicked() && !busy { self.show_versions = true; self.refresh(); }
                });
            });
            divider(ui);
            ui.columns(2,|columns| {
                if let Ok(bundle) = &self.bundle {
                    columns[0].label(format!("Client to install: {}",bundle.client_version));
                    columns[0].label(format!("BYOLD to install: {}",bundle.hub_version));
                    columns[0].small(format!("Build: {}",bundle.build));
                } else { columns[0].label("Client to install: unavailable"); columns[0].label("BYOLD to install: unavailable"); }
                columns[1].label(format!("Your client: {}",self.installed.as_ref().map_or("not installed",|v| v.manifest.client_version.as_str())));
                columns[1].label(format!("Your BYOLD: {}",self.installed.as_ref().map_or("not installed",|v| v.manifest.hub_version.as_str())));
            });
            ui.add_space(8.0);
            let spacing = ui.spacing().item_spacing.y;
            ui.spacing_mut().item_spacing.y = 0.0;
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                ui.add_enabled(false,egui::Button::new("Select build")).on_disabled_hover_text("GitHub release selection is unavailable until the repository is published.");
                if ui.add_enabled(!busy,egui::Button::new("Select folder")).clicked()
                    && let Some(folder) = rfd::FileDialog::new().set_title("Install BYOLD here").set_directory(&self.folder).pick_folder() {
                    if let Some(folder) = folder.to_str() { self.folder = folder.into(); self.refresh(); }
                    else { self.error = Some("Choose a folder with a UTF-8 path.".into()); }
                }
            });
            ui.add_space(4.0);
            if ui.add_enabled(!busy,egui::TextEdit::singleline(&mut self.folder).desired_width(ui.available_width())).changed() { self.refresh(); }
            ui.spacing_mut().item_spacing.y = spacing;
            ui.add_space(10.0);
            ui.add_enabled(!busy,egui::Checkbox::new(&mut self.shortcut,"Create desktop shortcut"));
            if cfg!(windows) { ui.add_enabled(!busy,egui::Checkbox::new(&mut self.start_menu,"Create Start Menu shortcut")); }
            ui.add_enabled(!busy,egui::Checkbox::new(&mut self.uninstall_old,"Uninstall old build"));
            if let Err(error) = &self.bundle { ui.colored_label(Color32::LIGHT_RED,error); }
            ui.add_space((ui.available_height()-96.0).max(24.0));
            ui.vertical_centered(|ui| {
                let success = self.success_until.is_some();
                let label = if success { "" } else { "Install BYOLD" };
                let response = ui.add_enabled(!busy && self.bundle.is_ok() && !success,
                    egui::Button::new(RichText::new(label).size(20.0)).min_size(egui::vec2(280.0,64.0)));
                if success {
                    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button,false,"Installation complete"));
                    let center = response.rect.center();
                    ui.painter().add(egui::Shape::line(vec![center+egui::vec2(-13.0,0.0),center+egui::vec2(-4.0,9.0),center+egui::vec2(15.0,-11.0)],egui::Stroke::new(4.0_f32,Color32::GREEN)));
                }
                if response.clicked() { self.prepare(ui.input(|input| input.modifiers.shift)); }
            });
        });
        if let Some(version) = self.delete.clone() {
            let mut debug_icon = self.debug_icon.take();
            warning_ui::warning(&ctx,egui::Id::unique("delete-version"),"Delete installed version?",warning_ui::YELLOW,warning_ui::Icon::Warning,&mut debug_icon,|ui| {
                ui.label(format!("Delete {}?",version.manifest.client_version));
                ui.label(&version.directory);
                ui.label("This permanently removes this version and its bundled files. This cannot be undone.");
                ui.small("(Hold Shift while clicking delete to skip this warning.)");
                ui.horizontal(|ui| {
                    if ui.button("Cancel").clicked() { self.delete = None; }
                    if ui.button("Delete").clicked() {
                        self.delete = None;
                        if let Err(error) = install::delete_version(&PathBuf::from(&self.folder),&version.directory) { self.error = Some(error.to_string()); }
                        self.refresh();
                    }
                });
            });
            self.debug_icon = debug_icon;
        }
        if let Some(warning) = self.warnings.front().copied() {
            let mut debug_icon = self.debug_icon.take();
            warning_ui::warning(&ctx,egui::Id::unique("payload-warning"),warning.title(),warning.colors(),warning.icon(),&mut debug_icon,|ui| {
                    warning.body(ui);
                    ui.horizontal(|ui| {
                        match warning {
                            warnings::Warning::Fonts => {
                                if ui.button("Download Fonts").clicked() { self.warnings.pop_front(); self.start(fonts::Source::Download); }
                                if ui.button("Select Folder").clicked()
                                    && let Some(folder) = rfd::FileDialog::new().set_title("Select Windows font folder").pick_folder() {
                                    self.warnings.pop_front(); self.start(fonts::Source::Folder(folder));
                                }
                                if ui.button("Run Without").clicked() { self.warnings.pop_front(); self.start(fonts::Source::None); }
                            }
                            _ => {
                                if ui.button("OK").clicked() {
                                    self.warnings.pop_front();
                                    if self.warnings.is_empty() { self.start(fonts::Source::None); }
                                }
                                if ui.button("Cancel").clicked() { self.warnings.clear(); }
                            }
                        }
                    });
            });
            self.debug_icon = debug_icon;
        }
        if let Some(root) = self.welcome.clone() {
            let mut debug_icon = self.debug_icon.take();
            warning_ui::warning(&ctx,egui::Id::unique("installed-welcome"),"BYOLD Installed",warning_ui::GREEN,warning_ui::Icon::Success,&mut debug_icon,|ui| {
                ui.label("BYOLD has been installed successfully. Would you like to open the hub?");
                ui.add_space(4.0);
                ui.label("(You won't get this popup again.)");
                ui.add_space(4.0);
                ui.small("(Holding Shift when installing skips only optional warnings.)");
                ui.horizontal(|ui| {
                    if ui.button("Open Hub").clicked() {
                        match install::open_hub(&root) {
                            Ok(()) => self.welcome = None,
                            Err(error) => self.error = Some(format!("Could not open the hub: {error}")),
                        }
                    }
                    if ui.button("Not Now").clicked() { self.welcome = None; }
                });
            });
            self.debug_icon = debug_icon;
        }
        if let Some(error) = self.error.clone() {
            egui::Modal::new(egui::Id::unique("install-error")).show(&ctx,|ui| {
                ui.set_max_width(460.0); ui.heading("Installation error"); ui.label(error);
                if ui.button("OK").clicked() { self.error = None; }
            });
        }
    }
}

fn install_local(archive: PathBuf, keep_old: bool) -> std::io::Result<()> {
    let root = byold::default_install_dir()?;
    let bytes = std::fs::read(archive)?;
    let previous = if keep_old { Vec::new() } else { install::installed_versions(&root)? };
    let installed = install::install(&bytes, &root, false, cfg!(windows), None, |_, _| {})?;
    println!("Installed {} in {}", installed.manifest.build, root.display());
    for version in previous {
        if let Err(error) = install::delete_version(&root, &version.directory) {
            eprintln!("Could not remove {}: {error}", version.directory);
        }
    }
    Ok(())
}

fn main() -> eframe::Result {
    // Only development builds without an embedded payload accept a local archive.
    let mut args = std::env::args_os().skip(1);
    if install::BUNDLE.is_empty() && args.next().is_some_and(|arg| arg == "--install-bundle") {
        let archive = args.next().map(PathBuf::from);
        let keep_old = match args.next() {
            None => false,
            Some(flag) if flag == "--keep-old" && args.next().is_none() => true,
            _ => std::process::exit(2),
        };
        let Some(archive) = archive else { std::process::exit(2) };
        if let Err(error) = install_local(archive, keep_old) {
            eprintln!("Installation failed: {error}");
            std::process::exit(1);
        }
        return Ok(());
    }
    if std::env::args().any(|arg| arg == "--inspect") {
        match install::bundled_manifest() { Ok(manifest) => println!("{}",serde_json::to_string_pretty(&manifest).unwrap()), Err(error) => { eprintln!("{error}"); std::process::exit(1); } }
        return Ok(());
    }
    eframe::run_native(concat!("Adderall (v",env!("CARGO_PKG_VERSION"),")"),eframe::NativeOptions { viewport: egui::ViewportBuilder::default().with_inner_size([640.0,430.0]).with_min_inner_size([580.0,390.0]), ..Default::default() },
        Box::new(|cc| { cc.egui_ctx.set_visuals(egui::Visuals::dark()); Ok(Box::new(Installer::new())) }))
}
