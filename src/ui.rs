use std::path::PathBuf;
use std::process::Command;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use iced::widget::{
    button, checkbox, column, container, horizontal_rule, progress_bar, row, svg, text,
    vertical_space,
};
use iced::{
    Alignment, Background, Border, Color, Element, Length, Subscription, Task, Theme,
};

use agy_updater::detect::{
    find_running_antigravity, inspect_archive, inspect_installed, AppTarget, ArchivePreview,
    InstalledInfo, RunningProcess, XdgPaths,
};
use agy_updater::installer::{install_archive, InstallOptions, InstallResult};
use agy_updater::self_update::{check_latest_release, perform_self_update, UpdateCheck};

const APP_ICON_SVG: &[u8] = include_bytes!("../assets/antigravity.svg");

pub fn run_gui(initial_archive: Option<PathBuf>) -> iced::Result {
    iced::application(App::title, App::update, App::view)
        .subscription(App::subscription)
        .theme(App::theme)
        .window(iced::window::Settings {
            size: iced::Size::new(580.0, 660.0),
            min_size: Some(iced::Size::new(480.0, 560.0)),
            ..Default::default()
        })
        .run_with(move || App::new(initial_archive.clone()))
}

#[derive(Debug, Clone)]
pub enum Message {
    SelectTarget(AppTarget),
    ToggleDesktopShortcut(bool),
    FileHovered(bool),
    OpenFilePicker,
    FilePickerResult(Option<PathBuf>),
    FileSelected(PathBuf),
    ArchiveInspected(Result<ArchivePreview, String>),
    StartInstall,
    ProgressTick,
    InstallFinished(Result<InstallResult, String>),
    LaunchApp,
    Reset,
    RefreshStatus,
    CheckSelfUpdate,
    SelfUpdateChecked(Result<UpdateCheck, String>),
    StartSelfUpdate(String),
    SelfUpdateFinished(Result<PathBuf, String>),
}

#[derive(Debug, Clone, PartialEq)]
enum Phase {
    Idle,
    Inspecting,
    Ready,
    Installing,
    Done,
    Error,
}

#[derive(Debug, Clone)]
enum SelfUpdateState {
    Idle,
    Checking,
    UpToDate,
    NoReleases,
    Available { latest: String, download_url: String },
    Updating { latest: String },
    Updated { latest: String },
    Error(String),
}

struct App {
    paths: Result<XdgPaths, String>,
    target: AppTarget,
    installed: Option<InstalledInfo>,
    running: Vec<RunningProcess>,
    create_desktop_shortcut: bool,
    is_hovered: bool,
    phase: Phase,
    preview: Option<ArchivePreview>,
    progress: f32,
    status_text: String,
    shared_progress: Arc<Mutex<(f32, String)>>,
    result: Option<InstallResult>,
    error_message: Option<String>,
    self_update: SelfUpdateState,
}

impl App {
    fn new(initial_archive: Option<PathBuf>) -> (Self, Task<Message>) {
        let paths = XdgPaths::from_env();
        let target = AppTarget::Desktop;
        let (installed, running) = match &paths {
            Ok(p) => (
                Some(inspect_installed(p, target)),
                find_running_antigravity(target, p),
            ),
            Err(_) => (None, Vec::new()),
        };

        let app = Self {
            paths,
            target,
            installed,
            running,
            create_desktop_shortcut: false,
            is_hovered: false,
            phase: Phase::Idle,
            preview: None,
            progress: 0.0,
            status_text: "Drop Antigravity.tar.gz or Antigravity IDE.tar.gz here".to_string(),
            shared_progress: Arc::new(Mutex::new((0.0, String::new()))),
            result: None,
            error_message: None,
            self_update: SelfUpdateState::Idle,
        };

        let task = if let Some(path) = initial_archive {
            Task::done(Message::FileSelected(path))
        } else {
            Task::none()
        };

        (app, task)
    }

    fn title(&self) -> String {
        format!("Antigravity Installer & Updater v{}", env!("CARGO_PKG_VERSION"))
    }

    fn theme(&self) -> Theme {
        Theme::Dark
    }

    fn refresh_system_state(&mut self) {
        if let Ok(p) = &self.paths {
            self.installed = Some(inspect_installed(p, self.target));
            self.running = find_running_antigravity(self.target, p);
        }
    }

    fn update(&mut self, message: Message) -> Task<Message> {
        match message {
            Message::SelectTarget(target) => {
                self.target = target;
                self.refresh_system_state();
                Task::none()
            }
            Message::ToggleDesktopShortcut(val) => {
                self.create_desktop_shortcut = val;
                Task::none()
            }
            Message::FileHovered(hovered) => {
                self.is_hovered = hovered;
                Task::none()
            }
            Message::OpenFilePicker => Task::perform(
                async {
                    rfd::AsyncFileDialog::new()
                        .set_title("Select Antigravity .tar.gz")
                        .add_filter("Tar Gzip Archive", &["gz", "tgz"])
                        .pick_file()
                        .await
                        .map(|h| h.path().to_path_buf())
                },
                Message::FilePickerResult,
            ),
            Message::FilePickerResult(Some(path)) | Message::FileSelected(path) => {
                self.is_hovered = false;
                self.phase = Phase::Inspecting;
                self.error_message = None;
                self.result = None;
                self.status_text = format!(
                    "Inspecting {}...",
                    path.file_name()
                        .and_then(|n| n.to_str())
                        .unwrap_or("archive")
                );
                Task::perform(
                    async move {
                        tokio::task::spawn_blocking(move || inspect_archive(&path))
                            .await
                            .unwrap_or_else(|e| Err(e.to_string()))
                    },
                    Message::ArchiveInspected,
                )
            }
            Message::FilePickerResult(None) => Task::none(),
            Message::ArchiveInspected(Ok(preview)) => {
                self.target = preview.suggested_target;
                self.refresh_system_state();
                self.preview = Some(preview);
                self.phase = Phase::Ready;
                self.status_text = "Ready to install".to_string();
                Task::none()
            }
            Message::ArchiveInspected(Err(err)) => {
                self.preview = None;
                self.phase = Phase::Error;
                self.error_message = Some(err);
                Task::none()
            }
            Message::StartInstall => {
                let (Some(preview), Ok(paths)) = (&self.preview, &self.paths) else {
                    return Task::none();
                };
                self.phase = Phase::Installing;
                self.progress = 0.02;
                self.status_text = "Starting install...".to_string();
                self.error_message = None;

                let opts = InstallOptions {
                    archive_path: preview.path.clone(),
                    target: self.target,
                    create_desktop_shortcut: self.create_desktop_shortcut,
                    paths: paths.clone(),
                };
                let shared = self.shared_progress.clone();
                if let Ok(mut guard) = shared.lock() {
                    *guard = (0.02, "Starting install...".to_string());
                }

                Task::perform(
                    async move {
                        tokio::task::spawn_blocking(move || {
                            install_archive(&opts, |p, msg| {
                                if let Ok(mut guard) = shared.lock() {
                                    *guard = (p, msg.to_string());
                                }
                            })
                        })
                        .await
                        .unwrap_or_else(|e| Err(format!("Task failed: {e}")))
                    },
                    Message::InstallFinished,
                )
            }
            Message::ProgressTick => {
                if self.phase == Phase::Installing {
                    if let Ok(guard) = self.shared_progress.lock() {
                        self.progress = guard.0;
                        if !guard.1.is_empty() {
                            self.status_text = guard.1.clone();
                        }
                    }
                }
                Task::none()
            }
            Message::InstallFinished(Ok(res)) => {
                self.progress = 1.0;
                self.phase = Phase::Done;
                self.result = Some(res);
                self.status_text = "Complete".to_string();
                self.refresh_system_state();
                Task::none()
            }
            Message::InstallFinished(Err(err)) => {
                self.phase = Phase::Error;
                self.error_message = Some(err);
                Task::none()
            }
            Message::LaunchApp => {
                if let Some(res) = &self.result {
                    let _ = Command::new(&res.binary_path).spawn();
                } else if let Some(info) = &self.installed {
                    let bin = info.install_dir.join(self.target.default_binary_name());
                    if bin.is_file() {
                        let _ = Command::new(bin).spawn();
                    }
                }
                Task::none()
            }
            Message::Reset => {
                self.phase = Phase::Idle;
                self.preview = None;
                self.result = None;
                self.error_message = None;
                self.progress = 0.0;
                self.status_text =
                    "Drop Antigravity.tar.gz or Antigravity IDE.tar.gz here".to_string();
                self.refresh_system_state();
                Task::none()
            }
            Message::RefreshStatus => {
                self.refresh_system_state();
                Task::none()
            }
            Message::CheckSelfUpdate => {
                self.self_update = SelfUpdateState::Checking;
                Task::perform(
                    async {
                        tokio::task::spawn_blocking(check_latest_release)
                            .await
                            .unwrap_or_else(|e| Err(e.to_string()))
                    },
                    Message::SelfUpdateChecked,
                )
            }
            Message::SelfUpdateChecked(Ok(UpdateCheck::UpToDate { .. })) => {
                self.self_update = SelfUpdateState::UpToDate;
                Task::none()
            }
            Message::SelfUpdateChecked(Ok(UpdateCheck::NoReleasesYet)) => {
                self.self_update = SelfUpdateState::NoReleases;
                Task::none()
            }
            Message::SelfUpdateChecked(Ok(UpdateCheck::Available {
                latest,
                download_url,
                ..
            })) => {
                self.self_update = SelfUpdateState::Available {
                    latest,
                    download_url,
                };
                Task::none()
            }
            Message::SelfUpdateChecked(Err(err)) => {
                self.self_update = SelfUpdateState::Error(err);
                Task::none()
            }
            Message::StartSelfUpdate(url) => {
                let latest = match &self.self_update {
                    SelfUpdateState::Available { latest, .. } => latest.clone(),
                    _ => "latest".to_string(),
                };
                self.self_update = SelfUpdateState::Updating { latest };
                Task::perform(
                    async move {
                        tokio::task::spawn_blocking(move || perform_self_update(&url))
                            .await
                            .unwrap_or_else(|e| Err(e.to_string()))
                    },
                    Message::SelfUpdateFinished,
                )
            }
            Message::SelfUpdateFinished(Ok(_)) => {
                let latest = match &self.self_update {
                    SelfUpdateState::Updating { latest } => latest.clone(),
                    _ => "latest".to_string(),
                };
                self.self_update = SelfUpdateState::Updated { latest };
                Task::none()
            }
            Message::SelfUpdateFinished(Err(err)) => {
                self.self_update = SelfUpdateState::Error(err);
                Task::none()
            }
        }
    }

    fn subscription(&self) -> Subscription<Message> {
        let window_events = iced::event::listen_with(|event, _status, _id| match event {
            iced::Event::Window(win_ev) => match win_ev {
                iced::window::Event::FileHovered(_) => Some(Message::FileHovered(true)),
                iced::window::Event::FilesHoveredLeft => Some(Message::FileHovered(false)),
                iced::window::Event::FileDropped(path) => Some(Message::FileSelected(path)),
                _ => None,
            },
            _ => None,
        });

        if self.phase == Phase::Installing {
            let tick = iced::time::every(Duration::from_millis(80)).map(|_| Message::ProgressTick);
            Subscription::batch([window_events, tick])
        } else {
            window_events
        }
    }

    fn view(&self) -> Element<'_, Message> {
        let icon_handle = svg::Handle::from_memory(APP_ICON_SVG);

        let update_btn_label = match &self.self_update {
            SelfUpdateState::Checking => "Checking...",
            SelfUpdateState::Updating { .. } => "Updating...",
            _ => "Check Update",
        };
        let can_check_update = !matches!(
            self.self_update,
            SelfUpdateState::Checking | SelfUpdateState::Updating { .. }
        );

        let header = row![
            svg(icon_handle).width(34).height(34),
            column![
                text("Antigravity Installer & Updater").size(18),
                text(format!("v{}", env!("CARGO_PKG_VERSION")))
                    .size(12)
                    .color(Color::from_rgb(0.58, 0.64, 0.72)),
            ]
            .spacing(2),
            iced::widget::horizontal_space(),
            button(text(update_btn_label).size(12))
                .padding([6, 10])
                .on_press_maybe(can_check_update.then_some(Message::CheckSelfUpdate)),
            button(text("Refresh").size(12))
                .padding([6, 10])
                .on_press(Message::RefreshStatus),
        ]
        .spacing(8)
        .align_y(Alignment::Center);

        let target_row = row![
            target_button(AppTarget::Desktop, self.target, self.phase != Phase::Installing),
            target_button(AppTarget::Ide, self.target, self.phase != Phase::Installing),
        ]
        .spacing(10);

        let status_card = self.view_status_card();
        let main_area = self.view_main_area();

        let shortcut_toggle = checkbox(
            "Also create Desktop shortcut (~/Desktop)",
            self.create_desktop_shortcut,
        )
        .on_toggle_maybe(
            (self.phase != Phase::Installing).then_some(Message::ToggleDesktopShortcut),
        )
        .size(16)
        .text_size(13);

        let mut col = column![header, horizontal_rule(1)].spacing(12);

        if let Some(banner) = self.view_self_update_banner() {
            col = col.push(banner);
        }

        col = col
            .push(target_row)
            .push(status_card)
            .push(main_area)
            .push(shortcut_toggle)
            .padding(20)
            .max_width(560);

        container(col)
            .width(Length::Fill)
            .height(Length::Fill)
            .center_x(Length::Fill)
            .style(|_theme| container::Style {
                background: Some(Background::Color(Color::from_rgb(0.06, 0.08, 0.12))),
                ..Default::default()
            })
            .into()
    }

    fn view_self_update_banner(&self) -> Option<Element<'_, Message>> {
        match &self.self_update {
            SelfUpdateState::Idle | SelfUpdateState::Checking => None,
            SelfUpdateState::UpToDate => Some(
                banner_box(
                    row![text(format!(
                        "agy-updater is up to date (v{})",
                        env!("CARGO_PKG_VERSION")
                    ))
                    .size(12)
                    .color(Color::from_rgb(0.29, 0.87, 0.50))]
                    .into(),
                    Color::from_rgb(0.20, 0.55, 0.35),
                ),
            ),
            SelfUpdateState::NoReleases => Some(
                banner_box(
                    text("No updates available")
                        .size(12)
                        .color(Color::from_rgb(0.70, 0.78, 0.88))
                        .into(),
                    Color::from_rgb(0.25, 0.32, 0.45),
                ),
            ),
            SelfUpdateState::Available {
                latest,
                download_url,
            } => Some(banner_box(
                row![
                    text(format!("New agy-updater release available: {latest}")).size(12),
                    iced::widget::horizontal_space(),
                    button(text(format!("Update to {latest}")).size(12))
                        .padding([5, 10])
                        .on_press(Message::StartSelfUpdate(download_url.clone())),
                ]
                .align_y(Alignment::Center)
                .into(),
                Color::from_rgb(0.23, 0.51, 0.96),
            )),
            SelfUpdateState::Updating { latest } => Some(banner_box(
                text(format!("Downloading & installing agy-updater {latest}..."))
                    .size(12)
                    .color(Color::from_rgb(0.22, 0.74, 0.97))
                    .into(),
                Color::from_rgb(0.22, 0.74, 0.97),
            )),
            SelfUpdateState::Updated { latest } => Some(banner_box(
                text(format!(
                    "Updated agy-updater to {latest}. Restart app to use the new version."
                ))
                .size(12)
                .color(Color::from_rgb(0.29, 0.87, 0.50))
                .into(),
                Color::from_rgb(0.20, 0.70, 0.45),
            )),
            SelfUpdateState::Error(err) => Some(banner_box(
                text(format!("Update check failed: {err}"))
                    .size(12)
                    .color(Color::from_rgb(0.97, 0.44, 0.44))
                    .into(),
                Color::from_rgb(0.80, 0.30, 0.30),
            )),
        }
    }

    fn view_status_card(&self) -> Element<'_, Message> {
        let installed_line = match &self.installed {
            Some(info) if info.installed => {
                let ver = info.version.as_deref().unwrap_or("unknown");
                format!("Installed: v{ver}  •  {}", info.install_dir.display())
            }
            Some(info) => format!("Not installed yet ({})", info.install_dir.display()),
            None => "Unable to resolve XDG directories".to_string(),
        };

        let running_line = if self.running.is_empty() {
            "Status: not running".to_string()
        } else {
            "Status: running (safe to update while open)".to_string()
        };

        let running_color = if self.running.is_empty() {
            Color::from_rgb(0.58, 0.64, 0.72)
        } else {
            Color::from_rgb(0.96, 0.75, 0.25)
        };

        container(
            column![
                text(installed_line).size(13),
                text(running_line).size(12).color(running_color),
            ]
            .spacing(4),
        )
        .width(Length::Fill)
        .padding(12)
        .style(|_theme| container::Style {
            background: Some(Background::Color(Color::from_rgb(0.10, 0.13, 0.19))),
            border: Border {
                color: Color::from_rgb(0.18, 0.22, 0.30),
                width: 1.0,
                radius: 8.0.into(),
            },
            ..Default::default()
        })
        .into()
    }

    fn view_main_area(&self) -> Element<'_, Message> {
        match self.phase {
            Phase::Idle | Phase::Inspecting => {
                let border_color = if self.is_hovered {
                    Color::from_rgb(0.22, 0.74, 0.97)
                } else {
                    Color::from_rgb(0.24, 0.30, 0.42)
                };
                let bg = if self.is_hovered {
                    Color::from_rgb(0.10, 0.18, 0.27)
                } else {
                    Color::from_rgb(0.08, 0.11, 0.16)
                };

                let choose_btn = button(text("Choose .tar.gz file").size(14))
                    .padding([10, 18])
                    .on_press_maybe(
                        (self.phase == Phase::Idle).then_some(Message::OpenFilePicker),
                    );

                container(
                    column![
                        text(if self.is_hovered {
                            "Release to load archive"
                        } else {
                            "Drag & drop Antigravity .tar.gz here"
                        })
                        .size(16),
                        text(&self.status_text)
                            .size(12)
                            .color(Color::from_rgb(0.58, 0.64, 0.72)),
                        vertical_space().height(8),
                        choose_btn,
                    ]
                    .spacing(8)
                    .align_x(Alignment::Center),
                )
                .width(Length::Fill)
                .height(Length::Fixed(210.0))
                .center_x(Length::Fill)
                .center_y(Length::Fill)
                .style(move |_theme| container::Style {
                    background: Some(Background::Color(bg)),
                    border: Border {
                        color: border_color,
                        width: 2.0,
                        radius: 12.0.into(),
                    },
                    ..Default::default()
                })
                .into()
            }
            Phase::Ready => {
                let preview = self.preview.as_ref().expect("preview present in Ready");
                let size_mb = (preview.size_bytes as f64) / (1024.0 * 1024.0);
                let new_ver = preview.detected_version.as_deref().unwrap_or("unknown");

                let old_ver = self
                    .installed
                    .as_ref()
                    .and_then(|i| i.version.as_deref());
                let version_summary = match old_ver {
                    Some(old) => format!("Version: v{old} -> v{new_ver}"),
                    None => format!("Version: v{new_ver} (fresh install)"),
                };

                container(
                    column![
                        text(&preview.file_name).size(16),
                        text(format!(
                            "{size_mb:.1} MB  •  {} entries  •  Target: {}",
                            preview.entry_count,
                            self.target.display_name()
                        ))
                        .size(12)
                        .color(Color::from_rgb(0.58, 0.64, 0.72)),
                        text(version_summary).size(13),
                        vertical_space().height(10),
                        row![
                            button(text("Install / Update").size(14))
                                .padding([10, 20])
                                .on_press(Message::StartInstall),
                            button(text("Cancel").size(14))
                                .padding([10, 16])
                                .on_press(Message::Reset),
                        ]
                        .spacing(10),
                    ]
                    .spacing(8),
                )
                .width(Length::Fill)
                .padding(18)
                .style(|_theme| container::Style {
                    background: Some(Background::Color(Color::from_rgb(0.09, 0.13, 0.20))),
                    border: Border {
                        color: Color::from_rgb(0.23, 0.51, 0.96),
                        width: 1.5,
                        radius: 12.0.into(),
                    },
                    ..Default::default()
                })
                .into()
            }
            Phase::Installing => container(
                column![
                    text(format!("Installing {}...", self.target.display_name())).size(16),
                    progress_bar(0.0..=1.0, self.progress),
                    text(&self.status_text)
                        .size(13)
                        .color(Color::from_rgb(0.70, 0.78, 0.88)),
                ]
                .spacing(12),
            )
            .width(Length::Fill)
            .padding(20)
            .style(|_theme| container::Style {
                background: Some(Background::Color(Color::from_rgb(0.09, 0.13, 0.20))),
                border: Border {
                    color: Color::from_rgb(0.22, 0.74, 0.97),
                    width: 1.5,
                    radius: 12.0.into(),
                },
                ..Default::default()
            })
            .into(),
            Phase::Done => {
                let res = self.result.as_ref().expect("result present in Done");
                let ver = res.version.as_deref().unwrap_or("unknown");
                let note = if res.was_running {
                    "Old process is still open; restart it to use the new version."
                } else if res.replaced_previous {
                    "Previous installation replaced cleanly."
                } else {
                    "Installed cleanly with official icon and desktop entry."
                };

                container(
                    column![
                        text(format!("{} ready (v{ver})", res.target.display_name()))
                            .size(16)
                            .color(Color::from_rgb(0.29, 0.87, 0.50)),
                        text(note).size(13),
                        text(format!("App: {}", res.install_dir.display()))
                            .size(12)
                            .color(Color::from_rgb(0.58, 0.64, 0.72)),
                        text(format!("Desktop: {}", res.desktop_file.display()))
                            .size(12)
                            .color(Color::from_rgb(0.58, 0.64, 0.72)),
                        text(format!("Icon: {}", res.icon_path.display()))
                            .size(12)
                            .color(Color::from_rgb(0.58, 0.64, 0.72)),
                        vertical_space().height(8),
                        row![
                            button(text(format!("Launch {}", res.target.desktop_name())).size(14))
                                .padding([10, 18])
                                .on_press(Message::LaunchApp),
                            button(text("Install Another").size(14))
                                .padding([10, 16])
                                .on_press(Message::Reset),
                        ]
                        .spacing(10),
                    ]
                    .spacing(6),
                )
                .width(Length::Fill)
                .padding(18)
                .style(|_theme| container::Style {
                    background: Some(Background::Color(Color::from_rgb(0.08, 0.15, 0.13))),
                    border: Border {
                        color: Color::from_rgb(0.20, 0.70, 0.45),
                        width: 1.5,
                        radius: 12.0.into(),
                    },
                    ..Default::default()
                })
                .into()
            }
            Phase::Error => {
                let err = self.error_message.as_deref().unwrap_or("Unknown error");
                container(
                    column![
                        text("Operation failed")
                            .size(16)
                            .color(Color::from_rgb(0.97, 0.44, 0.44)),
                        text(err).size(13),
                        vertical_space().height(8),
                        button(text("Try Again").size(14))
                            .padding([10, 18])
                            .on_press(Message::Reset),
                    ]
                    .spacing(8),
                )
                .width(Length::Fill)
                .padding(18)
                .style(|_theme| container::Style {
                    background: Some(Background::Color(Color::from_rgb(0.16, 0.09, 0.10))),
                    border: Border {
                        color: Color::from_rgb(0.85, 0.30, 0.30),
                        width: 1.5,
                        radius: 12.0.into(),
                    },
                    ..Default::default()
                })
                .into()
            }
        }
    }
}

fn banner_box<'a>(content: Element<'a, Message>, border_color: Color) -> Element<'a, Message> {
    container(content)
        .width(Length::Fill)
        .padding([8, 12])
        .style(move |_theme| container::Style {
            background: Some(Background::Color(Color::from_rgb(0.09, 0.12, 0.18))),
            border: Border {
                color: border_color,
                width: 1.0,
                radius: 8.0.into(),
            },
            ..Default::default()
        })
        .into()
}

fn target_button<'a>(
    target: AppTarget,
    active: AppTarget,
    enabled: bool,
) -> Element<'a, Message> {
    let selected = target == active;
    let btn = button(text(target.display_name()).size(13))
        .width(Length::Fill)
        .padding([10, 14])
        .style(move |_theme, _status| button::Style {
            background: Some(Background::Color(if selected {
                Color::from_rgb(0.18, 0.36, 0.68)
            } else {
                Color::from_rgb(0.11, 0.14, 0.20)
            })),
            text_color: Color::WHITE,
            border: Border {
                color: if selected {
                    Color::from_rgb(0.35, 0.60, 0.98)
                } else {
                    Color::from_rgb(0.20, 0.25, 0.34)
                },
                width: 1.0,
                radius: 8.0.into(),
            },
            ..Default::default()
        });

    if enabled {
        btn.on_press(Message::SelectTarget(target)).into()
    } else {
        btn.into()
    }
}
