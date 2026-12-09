#![forbid(unsafe_code)]
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod artwork;
mod storefront;
mod storefront_theme;

use std::{
    borrow::Cow,
    collections::{BTreeMap, BTreeSet, VecDeque},
    path::PathBuf,
    rc::Rc,
    sync::{Arc, Mutex, mpsc},
    time::{Duration, Instant},
};

use devinstaller::{
    catalog::{Backend, Identity, Key, Kind, Product},
    install::{LocalFile, Snapshot, Store},
    providers::Operation,
};
use gpui::{
    Application, AssetSource, Context, Entity, ListAlignment, ListState, PathPromptOptions, Pixels,
    Render, ScrollHandle, ScrollWheelEvent, SharedString, Subscription, TitlebarOptions, Window,
    WindowBounds, WindowOptions, div, prelude::*, px, size,
};
use gpui_component::{
    Disableable, IconName, Root, Selectable, Sizable,
    button::{Button, ButtonVariants},
    input::{InputEvent, InputState},
    spinner::Spinner,
};

use rust_embed as _;
use storefront_theme::Palette;

const PAGE_SIZE: usize = 70;

struct Assets;

impl AssetSource for Assets {
    fn load(&self, path: &str) -> anyhow::Result<Option<Cow<'static, [u8]>>> {
        let embedded: &[u8] = match path {
            "branding/logo.png" => include_bytes!("../logo.png"),
            "icons/refresh.svg" => include_bytes!("../assets/refresh.svg"),
            _ => return gpui_component_assets::Assets.load(path),
        };
        Ok(Some(Cow::Borrowed(embedded)))
    }

    fn list(&self, path: &str) -> anyhow::Result<Vec<SharedString>> {
        gpui_component_assets::Assets.list(path)
    }
}

fn main() {
    Application::new().with_assets(Assets).run(|cx| {
        cx.set_http_client(Arc::new(artwork::Client::new(
            cx.background_executor().clone(),
        )));
        gpui_component::init(cx);
        cx.on_window_closed(|cx| {
            if cx.windows().is_empty() {
                cx.quit();
            }
        })
        .detach();
        let result = cx.open_window(
            WindowOptions {
                titlebar: Some(TitlebarOptions {
                    title: Some("DevInstaller".into()),
                    ..Default::default()
                }),
                window_bounds: Some(WindowBounds::centered(size(px(1100.), px(760.)), cx)),
                window_min_size: Some(size(px(700.), px(520.))),
                app_id: Some("io.devinstaller.DevInstaller".to_owned()),
                ..Default::default()
            },
            |window, cx| {
                storefront_theme::apply(window, cx);
                window
                    .observe_window_appearance(storefront_theme::apply)
                    .detach();
                let view = cx.new(|cx| StoreView::new(window, cx));
                cx.new(|cx| Root::new(view, window, cx))
            },
        );
        match result {
            Ok(_) => cx.activate(true),
            Err(error) => {
                eprintln!("Could not open DevInstaller: {error:#}");
                cx.quit();
            }
        }
    });
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Page {
    Explore,
    Search,
    Installed,
    Updates,
}

#[derive(Clone)]
enum Pending {
    Packages(Vec<(Key, Operation)>),
    Local(PathBuf, bool, bool),
}

struct ScrollMotion {
    started: Instant,
    from: Pixels,
    target: Pixels,
}

#[derive(Default)]
struct InstalledPackages {
    exact: BTreeSet<Key>,
    any_origin: BTreeMap<Backend, BTreeSet<String>>,
    identities: BTreeSet<Identity>,
}

impl InstalledPackages {
    fn new(products: &[Product]) -> Self {
        let exact = products
            .iter()
            .flat_map(|product| product.offers.iter().map(|offer| offer.key.clone()))
            .collect::<BTreeSet<_>>();
        let mut any_origin = BTreeMap::<Backend, BTreeSet<String>>::new();
        for key in &exact {
            if key.origin.is_empty() || matches!(key.backend, Backend::WinGet | Backend::PackageKit)
            {
                any_origin
                    .entry(key.backend)
                    .or_default()
                    .insert(key.id.clone());
            }
        }
        let identities = products
            .iter()
            .map(|product| product.identity.clone())
            .collect();
        Self {
            exact,
            any_origin,
            identities,
        }
    }

    fn contains(&self, choice: &Key) -> bool {
        self.exact.contains(choice)
            || self
                .any_origin
                .get(&choice.backend)
                .is_some_and(|ids| ids.contains(&choice.id))
    }

    fn contains_product(&self, product: &Product) -> bool {
        self.identities.contains(&product.identity)
            || product.offers.iter().any(|offer| self.contains(&offer.key))
    }
}

struct StoreView {
    store: Option<Arc<Store>>,
    input: Entity<InputState>,
    library_input: Entity<InputState>,
    _input_events: [Subscription; 2],
    page: Page,
    about_open: bool,
    browse_scroll: ListState,
    browse_results: Rc<[usize]>,
    featured_results: Vec<usize>,
    detail_scroll: ScrollHandle,
    scroll_motion: Option<ScrollMotion>,
    query: String,
    library_query: String,
    details: Option<Product>,
    detail_request: u64,
    resolving_sources: bool,
    featured_index: usize,
    screenshot_index: usize,
    filter: Option<Kind>,
    selected: BTreeMap<Identity, Key>,
    installed: InstalledPackages,
    removable: BTreeSet<Key>,
    snapshot: Snapshot,
    generation: u64,
    loading: bool,
    visible: usize,
    pending: Option<Pending>,
    working: bool,
    status: Option<String>,
    logs: VecDeque<String>,
    show_logs: bool,
}

impl StoreView {
    fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let input =
            cx.new(|cx| InputState::new(window, cx).placeholder("Search apps, tools and packages"));
        let input_events = cx.subscribe_in(&input, window, |view, _, event, _, cx| {
            if matches!(event, InputEvent::PressEnter { .. }) {
                view.search(cx);
            }
        });
        let library_input = cx.new(|cx| InputState::new(window, cx).placeholder("Filter library"));
        let library_events =
            cx.subscribe_in(&library_input, window, |view, field, event, _, cx| {
                if matches!(event, InputEvent::Change) {
                    view.library_query = field.read(cx).value().trim().to_lowercase();
                    view.visible = PAGE_SIZE;
                    view.reset_scroll();
                    view.refresh_browse_results();
                    cx.notify();
                }
            });
        let mut view = Self {
            store: None,
            input,
            library_input,
            _input_events: [input_events, library_events],
            page: Page::Explore,
            about_open: false,
            browse_scroll: ListState::new(0, ListAlignment::Top, px(48.)),
            browse_results: Rc::default(),
            featured_results: Vec::new(),
            detail_scroll: ScrollHandle::new(),
            scroll_motion: None,
            query: String::new(),
            library_query: String::new(),
            details: None,
            detail_request: 0,
            resolving_sources: false,
            featured_index: 0,
            screenshot_index: 0,
            filter: None,
            selected: BTreeMap::new(),
            installed: InstalledPackages::default(),
            removable: BTreeSet::new(),
            snapshot: Snapshot::default(),
            generation: 0,
            loading: true,
            visible: PAGE_SIZE,
            pending: None,
            working: false,
            status: None,
            logs: VecDeque::new(),
            show_logs: false,
        };
        view.connect(cx);
        view
    }

    fn connect(&mut self, cx: &mut Context<Self>) {
        self.loading = true;
        self.status = None;
        cx.notify();
        cx.spawn(async move |weak, cx| {
            let store = cx
                .background_executor()
                .spawn(async { Store::open() })
                .await;
            let _ = weak.update(cx, |view, cx| match store {
                Ok(store) => {
                    view.store = Some(Arc::new(store));
                    view.load(cx);
                }
                Err(error) => {
                    view.loading = false;
                    view.status = Some(format!("Could not open the store · {error:#}"));
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn search(&mut self, cx: &mut Context<Self>) {
        self.query = self.input.read(cx).value().trim().to_owned();
        self.reset_scroll();
        self.visible = PAGE_SIZE;
        self.load(cx);
    }

    fn navigate(&mut self, page: Page, cx: &mut Context<Self>) {
        if std::mem::take(&mut self.about_open) && page == self.page {
            cx.notify();
            return;
        }
        if self.details.take().is_some() && page == self.page {
            self.scroll_motion = None;
            cx.notify();
            return;
        }
        if page == self.page {
            return;
        }
        self.pending = None;
        self.page = page;
        self.reset_scroll();
        self.visible = PAGE_SIZE;
        self.filter = None;
        self.snapshot = Snapshot::default();
        self.browse_results = Rc::default();
        self.featured_results.clear();
        cx.notify();
        self.load(cx);
    }

    fn load(&mut self, cx: &mut Context<Self>) {
        let Some(store) = self.store.clone() else {
            return;
        };
        self.generation += 1;
        let generation = self.generation;
        let query = self.query.clone();
        let page = self.page;
        self.loading = true;
        cx.notify();
        cx.spawn(async move |weak, cx| {
            let (snapshot, installed, removable) = cx
                .background_executor()
                .spawn(async move {
                    let snapshot = match page {
                        Page::Explore => store.search(""),
                        Page::Search => store.search(&query),
                        Page::Installed => store.inventory(false),
                        Page::Updates => store.inventory(true),
                    };
                    let inventory = match page {
                        Page::Explore | Page::Search => Some(store.inventory(false)),
                        _ => None,
                    };
                    let installed =
                        InstalledPackages::new(&inventory.as_ref().unwrap_or(&snapshot).products);
                    let removable = if page == Page::Installed {
                        installed
                            .exact
                            .iter()
                            .filter(|key| store.removable(key))
                            .cloned()
                            .collect()
                    } else {
                        BTreeSet::new()
                    };
                    (snapshot, installed, removable)
                })
                .await;
            let _ = weak.update(cx, |view, cx| {
                if generation == view.generation {
                    if let Some(details) = &mut view.details
                        && let Some(product) = snapshot
                            .products
                            .iter()
                            .find(|product| product.identity == details.identity)
                    {
                        *details = product.clone();
                    }
                    view.snapshot = snapshot;
                    view.refresh_browse_results();
                    view.refresh_featured_results();
                    view.installed = installed;
                    view.removable = removable;
                    view.loading = false;
                    view.resolve_detail_sources(cx);
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn resolve_detail_sources(&mut self, cx: &mut Context<Self>) {
        self.detail_request += 1;
        self.resolving_sources = false;
        let (Some(store), Some(product)) = (self.store.clone(), self.details.as_ref()) else {
            return;
        };
        let installed_only = self.page == Page::Installed;
        if !matches!(product.identity, Identity::Component(_))
            && (installed_only
                || !product
                    .offers
                    .iter()
                    .any(|offer| offer.key.backend == Backend::AppImage))
        {
            return;
        }

        let request = self.detail_request;
        let product = product.clone();
        self.resolving_sources = !installed_only;
        cx.spawn(async move |weak, cx| {
            let resolved = cx
                .background_executor()
                .spawn(async move { store.details(product, installed_only) })
                .await;
            let _ = weak.update(cx, |view, cx| {
                if view.detail_request == request
                    && view
                        .details
                        .as_ref()
                        .is_some_and(|details| details.identity == resolved.identity)
                {
                    view.details = Some(resolved);
                    view.resolving_sources = false;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn choose_local(&mut self, cx: &mut Context<Self>) {
        let picker = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: cfg!(target_os = "macos"),
            multiple: false,
            prompt: Some("Select an installer".into()),
        });
        cx.spawn(async move |weak, cx| {
            let result = picker.await;
            let _ = weak.update(cx, |view, cx| {
                match result {
                    Ok(Ok(Some(paths))) => {
                        if let Some(path) = paths.into_iter().next() {
                            view.pending = Some(Pending::Local(path, false, false));
                        }
                    }
                    Ok(Ok(None)) => {}
                    Ok(Err(error)) => {
                        view.status = Some(format!("Could not open file picker · {error:#}"))
                    }
                    Err(error) => view.status = Some(format!("File picker closed · {error:#}")),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn start(&mut self, pending: Pending, cx: &mut Context<Self>) {
        let Some(store) = self.store.clone() else {
            return;
        };
        if self.working {
            return;
        }
        self.pending = None;
        self.working = true;
        self.status = Some("Running installation task…".into());
        self.logs.clear();
        self.show_logs = true;
        cx.notify();

        let (done_tx, done_rx) = mpsc::channel();
        let queue = Arc::new(Mutex::new(VecDeque::new()));
        let work_queue = queue.clone();
        cx.background_executor()
            .spawn(async move {
                let log = |message| {
                    if let Ok(mut queue) = work_queue.lock() {
                        if queue.len() == 400 {
                            queue.pop_front();
                        }
                        queue.push_back(message);
                    }
                };
                let mut failures = 0;
                let mut total = 0;
                match pending {
                    Pending::Packages(packages) => {
                        let mut pacman_updated = false;
                        for (key, operation) in packages {
                            if key.backend == Backend::Pacman && operation == Operation::Update {
                                if pacman_updated {
                                    continue;
                                }
                                pacman_updated = true;
                            }
                            total += 1;
                            log(format!(
                                "{} {} · {}",
                                operation.label(),
                                key.id,
                                key.label()
                            ));
                            if let Err(error) = store.apply(&key, operation, &log) {
                                failures += 1;
                                log(format!("{error:#}"));
                            }
                        }
                    }
                    Pending::Local(path, portable, elevate) => {
                        total = 1;
                        if let Err(error) = LocalFile::open(path, portable, elevate)
                            .and_then(|file| store.apply_local(&file, &log))
                        {
                            failures += 1;
                            log(format!("{error:#}"));
                        }
                    }
                }
                let _ = done_tx.send((total, failures));
            })
            .detach();

        cx.spawn(async move |weak, cx| {
            loop {
                let result = done_rx.try_recv();
                let messages = queue.lock().map(|mut queue| std::mem::take(&mut *queue)).unwrap_or_default();
                let completed = !matches!(result, Err(mpsc::TryRecvError::Empty));
                if weak.update(cx, |view, cx| {
                    view.logs.extend(messages);
                    while view.logs.len() > 400 { view.logs.pop_front(); }
                    if completed {
                        view.working = false;
                        view.status = Some(match result {
                            Ok((1, 0)) => "Operation completed".into(),
                            Ok((total, 0)) => format!("{total} operations completed"),
                            Ok((total, failed)) => format!("{failed} of {total} operations failed. See activity for details."),
                            Err(_) => "The operation stopped unexpectedly".into(),
                        });
                        view.load(cx);
                    }
                    cx.notify();
                }).is_err() || completed { break; }
                cx.background_executor().timer(Duration::from_millis(150)).await;
            }
        }).detach();
    }

    fn package_action(&mut self, key: Key, operation: Operation, cx: &mut Context<Self>) {
        let review = operation == Operation::Remove
            || key.backend == Backend::Script
            || (key.backend == Backend::Pacman && operation == Operation::Update);
        let pending = Pending::Packages(vec![(key, operation)]);
        if review {
            self.pending = Some(pending);
            cx.notify();
        } else {
            self.start(pending, cx);
        }
    }

    fn reset_scroll(&mut self) {
        self.scroll_motion = None;
        if self.details.is_some() {
            self.detail_scroll.set_offset(Default::default());
        } else {
            self.browse_scroll.reset(0);
        }
    }

    fn scroll_detail(&mut self, event: &ScrollWheelEvent, cx: &mut Context<Self>) {
        let handle = self.detail_scroll.clone();
        let delta = event.delta.pixel_delta(px(34.)).y;
        if delta == px(0.) {
            return;
        }
        let offset = handle.offset();
        let limit = -handle.max_offset().height;
        if event.delta.precise() {
            self.scroll_motion = None;
            let mut position = offset;
            position.y = (position.y + delta).clamp(limit, px(0.));
            handle.set_offset(position);
        } else {
            let target = (self
                .scroll_motion
                .as_ref()
                .map_or(offset.y, |motion| motion.target)
                + delta)
                .clamp(limit, px(0.));
            if target == offset.y {
                self.scroll_motion = None;
            } else {
                self.scroll_motion = Some(ScrollMotion {
                    started: Instant::now(),
                    from: offset.y,
                    target,
                });
            }
        }
        cx.stop_propagation();
        cx.notify();
    }

    fn advance_scroll(&mut self, window: &Window) {
        let Some(motion) = &self.scroll_motion else {
            return;
        };
        let handle = &self.detail_scroll;
        let progress = (motion.started.elapsed().as_secs_f32() / 0.15).min(1.);
        let eased = 1. - (1. - progress).powi(3);
        let mut offset = handle.offset();
        offset.y = (motion.from + (motion.target - motion.from) * eased)
            .clamp(-handle.max_offset().height, px(0.));
        handle.set_offset(offset);
        if progress < 1. {
            window.request_animation_frame();
        } else {
            self.scroll_motion = None;
        }
    }

    fn review(&self, pending: Pending, cx: &Context<Self>) -> impl IntoElement {
        let palette = Palette::current(cx);
        let (title, copy, allowed) = match &pending {
            Pending::Packages(packages) => {
                let count = packages.len();
                let (key, operation) = &packages[0];
                let pacman = packages.iter().any(|(key, operation)| {
                    key.backend == Backend::Pacman && *operation == Operation::Update
                });
                let mut copy = if count == 1 {
                    format!("{} · {}", key.id, key.label())
                } else {
                    format!("{count} available updates")
                };
                if pacman {
                    copy.push_str("\npacman will perform a full system upgrade.");
                }
                (operation.label(), copy, true)
            }
            Pending::Local(path, portable, elevate) => {
                let check = LocalFile::open(path.clone(), *portable, *elevate);
                let allowed = check.is_ok();
                (
                    "Install from file",
                    check
                        .map(|file| file.description())
                        .unwrap_or_else(|error| format!("{}\n{error:#}", path.display())),
                    allowed,
                )
            }
        };
        let toggles = matches!(pending, Pending::Local(..));
        div()
            .flex()
            .flex_col()
            .gap_3()
            .p_4()
            .rounded_lg()
            .border_1()
            .border_color(palette.border())
            .bg(palette.surface())
            .child(
                div()
                    .text_lg()
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .child(title),
            )
            .child(div().text_sm().text_color(palette.muted()).child(copy))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap_2()
                    .when(toggles, |buttons| {
                        buttons
                            .child(
                                Button::new("portable")
                                    .outline()
                                    .small()
                                    .label("Portable command")
                                    .selected(matches!(&pending, Pending::Local(_, true, _)))
                                    .on_click(cx.listener(|view, _, _, cx| {
                                        if let Some(Pending::Local(_, portable, _)) =
                                            &mut view.pending
                                        {
                                            *portable = !*portable;
                                            cx.notify();
                                        }
                                    })),
                            )
                            .child(
                                Button::new("administrator")
                                    .outline()
                                    .small()
                                    .label("Run as administrator")
                                    .selected(matches!(&pending, Pending::Local(_, _, true)))
                                    .on_click(cx.listener(|view, _, _, cx| {
                                        if let Some(Pending::Local(_, _, elevate)) =
                                            &mut view.pending
                                        {
                                            *elevate = !*elevate;
                                            cx.notify();
                                        }
                                    })),
                            )
                    })
                    .child(div().flex_1())
                    .child(
                        Button::new("cancel")
                            .ghost()
                            .label("Cancel")
                            .on_click(cx.listener(|view, _, _, cx| {
                                view.pending = None;
                                cx.notify();
                            })),
                    )
                    .child(
                        Button::new("confirm")
                            .primary()
                            .label(title)
                            .disabled(!allowed || self.working)
                            .on_click(
                                cx.listener(move |view, _, _, cx| view.start(pending.clone(), cx)),
                            ),
                    ),
            )
    }

    fn activity(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let palette = Palette::current(cx);
        let messages = self.snapshot.messages.clone();
        let status = self
            .status
            .clone()
            .unwrap_or_else(|| format!("{} source messages", messages.len()));
        let has_details = !messages.is_empty() || !self.logs.is_empty();
        div()
            .flex()
            .flex_col()
            .rounded_lg()
            .border_1()
            .border_color(palette.border())
            .bg(palette.surface())
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .px_3()
                    .py_2()
                    .gap_3()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .text_sm()
                            .text_color(if self.working {
                                palette.accent()
                            } else {
                                palette.muted()
                            })
                            .when(self.working, |label| {
                                label.child(
                                    div().id("task-spinner").child(
                                        Spinner::new()
                                            .icon(IconName::LoaderCircle)
                                            .with_size(px(15.)),
                                    ),
                                )
                            })
                            .child(status),
                    )
                    .when(has_details, |row| {
                        row.child(
                            Button::new("activity-toggle")
                                .small()
                                .ghost()
                                .label(if self.show_logs {
                                    "Hide activity"
                                } else {
                                    "Show activity"
                                })
                                .on_click(cx.listener(|view, _, _, cx| {
                                    view.show_logs = !view.show_logs;
                                    cx.notify();
                                })),
                        )
                    }),
            )
            .when(self.show_logs && has_details, |panel| {
                panel.child(
                    div()
                        .id("log")
                        .overflow_y_scroll()
                        .on_scroll_wheel(|_, _, cx| cx.stop_propagation())
                        .max_h(px(155.))
                        .border_t_1()
                        .border_color(palette.border())
                        .px_3()
                        .py_2()
                        .text_xs()
                        .text_color(palette.muted())
                        .children(
                            self.logs
                                .iter()
                                .rev()
                                .map(|message| div().child(message.clone())),
                        )
                        .children(
                            messages
                                .into_iter()
                                .map(|message| div().text_color(palette.warning()).child(message)),
                        ),
                )
            })
    }
}

impl Render for StoreView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.advance_scroll(window);
        self.storefront(window.viewport_size().width, cx)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use devinstaller::catalog::Offer;

    #[test]
    fn installed_badges_match_origins_by_backend() {
        let mut flatpak = Key::new(Backend::Flatpak, "org.example.App");
        flatpak.origin = "flathub".to_owned();
        let mut winget = Key::new(Backend::WinGet, "Example.App");
        winget.origin = "winget".to_owned();
        let apt = Key::new(Backend::Apt, "example");
        let installed = InstalledPackages::new(&[Product {
            identity: Identity::Component("org.example.App".into()),
            offers: [flatpak.clone(), winget.clone(), apt.clone()]
                .into_iter()
                .map(|key| Offer::new(key, "Example", "1"))
                .collect(),
        }]);

        assert!(installed.contains(&flatpak));
        flatpak.origin = "other-remote".to_owned();
        assert!(!installed.contains(&flatpak));
        winget.origin = "other-source".to_owned();
        assert!(installed.contains(&winget));
        let mut apt_origin = apt;
        apt_origin.origin = "repository".to_owned();
        assert!(installed.contains(&apt_origin));
        assert!(!installed.contains(&Key::new(Backend::Dnf, "example")));

        let uninstalled_source = Key::new(Backend::AppImage, "example");
        assert!(!installed.contains(&uninstalled_source));
        assert!(installed.contains_product(&Product {
            identity: Identity::Component("org.example.App".into()),
            offers: vec![Offer::new(uninstalled_source, "Example", "1")],
        }));
    }

    #[test]
    fn interface_icons_are_embedded_in_debug_builds() {
        for path in ["icons/search.svg", "icons/refresh.svg"] {
            let icon = Assets.load(path).unwrap().unwrap();
            assert!(matches!(icon, Cow::Borrowed(bytes) if !bytes.is_empty()));
        }
    }
}
