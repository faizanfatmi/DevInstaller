#![forbid(unsafe_code)]
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

use std::{
    borrow::Cow,
    collections::{BTreeMap, BTreeSet, VecDeque},
    path::PathBuf,
    sync::{Arc, Mutex, mpsc},
    time::Duration,
};

use devinstaller::{
    catalog::{Backend, Identity, Key, Kind, Product},
    install::{LocalFile, Snapshot, Store},
    providers::Operation,
};
use gpui::{
    Application, AssetSource, Context, Entity, PathPromptOptions, Render, SharedString,
    Subscription, TitlebarOptions, Window, WindowBounds, WindowOptions, div, img, prelude::*, px,
    rgb, size,
};
use gpui_component::{
    Disableable, Icon, IconName, Root, Selectable, Sizable, Theme, ThemeMode,
    button::{Button, ButtonVariants, DropdownButton},
    input::{Input, InputEvent, InputState},
    menu::PopupMenuItem,
};

const BG: u32 = 0x151521;
const SIDEBAR: u32 = 0x1b1a29;
const PANEL: u32 = 0x211f31;
const BORDER: u32 = 0x353149;
const TEXT: u32 = 0xf1eef9;
const MUTED: u32 = 0xb6afc9;
const ACCENT: u32 = 0xcdbbff;
const WARNING: u32 = 0xf2bd88;
const PAGE_SIZE: usize = 70;

struct Assets;

impl AssetSource for Assets {
    fn load(&self, path: &str) -> anyhow::Result<Option<Cow<'static, [u8]>>> {
        if path == "branding/logo.png" {
            return Ok(Some(Cow::Borrowed(include_bytes!("../logo.png"))));
        }
        gpui_component_assets::Assets.load(path)
    }

    fn list(&self, path: &str) -> anyhow::Result<Vec<SharedString>> {
        gpui_component_assets::Assets.list(path)
    }
}

fn main() {
    Application::new().with_assets(Assets).run(|cx| {
        gpui_component::init(cx);
        Theme::change(ThemeMode::Dark, None, cx);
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
                window_min_size: Some(size(px(740.), px(540.))),
                ..Default::default()
            },
            |window, cx| {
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
    Installed,
    Updates,
}

impl Page {
    fn label(self) -> &'static str {
        match self {
            Self::Explore => "Explore",
            Self::Installed => "Installed",
            Self::Updates => "Updates",
        }
    }
}

#[derive(Clone)]
enum Pending {
    Packages(Vec<(Key, Operation)>),
    Local(PathBuf, bool, bool),
}

struct StoreView {
    store: Option<Arc<Store>>,
    input: Entity<InputState>,
    _input_events: Subscription,
    page: Page,
    query: String,
    filter: Option<Kind>,
    selected: BTreeMap<Identity, Key>,
    installed: BTreeSet<Key>,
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
        let mut view = Self {
            store: None,
            input,
            _input_events: input_events,
            page: Page::Explore,
            query: String::new(),
            filter: None,
            selected: BTreeMap::new(),
            installed: BTreeSet::new(),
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
        self.visible = PAGE_SIZE;
        self.load(cx);
    }

    fn navigate(&mut self, page: Page, cx: &mut Context<Self>) {
        if page == self.page {
            return;
        }
        self.page = page;
        self.visible = PAGE_SIZE;
        self.filter = None;
        self.snapshot = Snapshot::default();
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
                        Page::Explore => store.search(&query),
                        Page::Installed => store.inventory(false),
                        Page::Updates => store.inventory(true),
                    };
                    let inventory = match page {
                        Page::Explore => Some(store.inventory(false)),
                        _ => None,
                    };
                    let installed = inventory
                        .as_ref()
                        .unwrap_or(&snapshot)
                        .products
                        .iter()
                        .flat_map(|product| product.offers.iter().map(|offer| offer.key.clone()))
                        .collect::<BTreeSet<_>>();
                    let removable = if page == Page::Installed {
                        installed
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
                    view.snapshot = snapshot;
                    view.installed = installed;
                    view.removable = removable;
                    view.loading = false;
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

    fn sidebar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .flex()
            .flex_col()
            .w(px(216.))
            .flex_shrink_0()
            .h_full()
            .bg(rgb(SIDEBAR))
            .px_4()
            .py_6()
            .gap_7()
            .border_r_1()
            .border_color(rgb(BORDER))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_3()
                    .child(img("branding/logo.png").size(px(36.)).rounded_md())
                    .child(
                        div()
                            .text_lg()
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .child("DevInstaller"),
                    ),
            )
            .child(
                div().flex().flex_col().gap_2().children(
                    [
                        (Page::Explore, IconName::LayoutDashboard),
                        (Page::Installed, IconName::Inbox),
                        (Page::Updates, IconName::ArrowDown),
                    ]
                    .into_iter()
                    .map(|(page, icon)| {
                        Button::new(page.label())
                            .w_full()
                            .ghost()
                            .label(page.label())
                            .icon(icon)
                            .selected(self.page == page)
                            .on_click(cx.listener(move |view, _, _, cx| view.navigate(page, cx)))
                    }),
                ),
            )
            .child(div().flex_1())
            .child(
                Button::new("local")
                    .ghost()
                    .icon(IconName::Plus)
                    .label("Install from file")
                    .disabled(self.working || self.store.is_none())
                    .on_click(cx.listener(|view, _, _, cx| view.choose_local(cx))),
            )
    }

    fn header(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let refresh = Button::new("refresh")
            .ghost()
            .icon(IconName::Redo2)
            .label("Refresh")
            .disabled(self.loading || self.working)
            .on_click(cx.listener(|view, _, _, cx| {
                if view.store.is_none() {
                    view.connect(cx);
                } else {
                    view.load(cx);
                }
            }));
        let updates = self
            .snapshot
            .updates
            .iter()
            .map(|update| (update.installed.key.clone(), Operation::Update))
            .collect::<Vec<_>>();
        let has_updates = !updates.is_empty() && self.page == Page::Updates;
        div()
            .flex()
            .flex_col()
            .gap_4()
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_4()
                    .child(
                        div()
                            .text_size(px(31.))
                            .font_weight(gpui::FontWeight::BOLD)
                            .child(self.page.label()),
                    )
                    .child(div().flex().items_center().gap_2().child(refresh).when(
                        has_updates,
                        |bar| {
                            bar.child(
                                Button::new("update-all")
                                    .primary()
                                    .label("Update all")
                                    .disabled(self.loading || self.working)
                                    .on_click(cx.listener(move |view, _, _, cx| {
                                        view.pending = Some(Pending::Packages(updates.clone()));
                                        cx.notify();
                                    })),
                            )
                        },
                    )),
            )
            .when(self.page == Page::Explore, |header| {
                header
                    .child(
                        div()
                            .flex()
                            .gap_2()
                            .child(
                                div().flex_1().child(
                                    Input::new(&self.input)
                                        .prefix(Icon::new(IconName::Search))
                                        .cleanable(true),
                                ),
                            )
                            .child(
                                Button::new("search-submit")
                                    .primary()
                                    .label("Search")
                                    .on_click(cx.listener(|view, _, _, cx| view.search(cx))),
                            ),
                    )
                    .child(
                        div().flex().flex_wrap().gap_2().children(
                            [
                                None,
                                Some(Kind::Desktop),
                                Some(Kind::CommandLine),
                                Some(Kind::Library),
                                Some(Kind::Driver),
                                Some(Kind::Runtime),
                                Some(Kind::Sdk),
                                Some(Kind::Package),
                            ]
                            .into_iter()
                            .map(|filter| {
                                let label = filter.map_or("All", Kind::label);
                                Button::new(label)
                                    .small()
                                    .ghost()
                                    .label(label)
                                    .selected(self.filter == filter)
                                    .on_click(cx.listener(move |view, _, _, cx| {
                                        view.filter = filter;
                                        view.visible = PAGE_SIZE;
                                        cx.notify();
                                    }))
                            }),
                        ),
                    )
            })
    }

    fn explore_row(&self, product: &Product, row: usize, cx: &Context<Self>) -> impl IntoElement {
        let selection = self
            .selected
            .get(&product.identity)
            .and_then(|key| product.offers.iter().find(|offer| offer.key == *key))
            .unwrap_or_else(|| product.preferred());
        let installed = self.installed.contains(&selection.key)
            || self.installed.iter().any(|key| {
                key.backend == selection.key.backend
                    && key.id == selection.key.id
                    && (matches!(key.backend, Backend::WinGet | Backend::PackageKit)
                        || key.origin.is_empty())
            });
        let key = selection.key.clone();
        let id = product.identity.clone();
        let chosen = key.clone();
        let choices = product
            .offers
            .iter()
            .map(|offer| offer.key.clone())
            .collect::<Vec<_>>();
        let view = cx.weak_entity();
        let install = Button::new("install")
            .label(if installed { "Installed" } else { "Install" })
            .primary()
            .disabled(installed || self.working || self.loading)
            .on_click(cx.listener(move |view, _, _, cx| {
                view.package_action(key.clone(), Operation::Install, cx)
            }));
        let source = selection.key.label();
        item_shell(row, product).child(
            div()
                .flex()
                .items_center()
                .gap_3()
                .flex_shrink_0()
                .child(div().text_xs().text_color(rgb(MUTED)).child(source))
                .map(|bar| {
                    if choices.len() > 1 {
                        bar.child(
                            DropdownButton::new("source")
                                .primary()
                                .button(install)
                                .dropdown_menu(move |mut menu, _, _| {
                                    for choice in &choices {
                                        let (view, id, key) =
                                            (view.clone(), id.clone(), choice.clone());
                                        menu = menu.item(
                                            PopupMenuItem::new(choice.label())
                                                .checked(*choice == chosen)
                                                .on_click(move |_, _, cx| {
                                                    let _ = view.update(cx, |view, cx| {
                                                        view.selected
                                                            .insert(id.clone(), key.clone());
                                                        cx.notify();
                                                    });
                                                }),
                                        );
                                    }
                                    menu
                                }),
                        )
                    } else {
                        bar.child(install)
                    }
                }),
        )
    }

    fn installed_row(&self, product: &Product, row: usize, cx: &Context<Self>) -> impl IntoElement {
        item_shell(row, product).child(div().flex().flex_col().gap_2().children(
            product.offers.iter().enumerate().map(|(index, offer)| {
                let key = offer.key.clone();
                let can_remove = self.removable.contains(&key);
                div()
                    .flex()
                    .items_center()
                    .justify_end()
                    .gap_3()
                    .child(div().text_xs().text_color(rgb(MUTED)).child(format!(
                        "{}  {}",
                        key.label(),
                        offer.version
                    )))
                    .when(can_remove, |row| {
                        row.child(
                            Button::new(("remove", index))
                                .small()
                                .outline()
                                .label("Uninstall")
                                .disabled(self.working)
                                .on_click(cx.listener(move |view, _, _, cx| {
                                    view.package_action(key.clone(), Operation::Remove, cx)
                                })),
                        )
                    })
                    .when(!can_remove, |row| {
                        row.child(
                            div()
                                .text_xs()
                                .text_color(rgb(MUTED))
                                .child("Execution record"),
                        )
                    })
            }),
        ))
    }

    fn results(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let mut list = div()
            .id(self.page.label())
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .pr_1();
        if self.loading {
            return list.child(empty_state("Loading software…"));
        }
        if self.page == Page::Updates {
            if self.snapshot.updates.is_empty() {
                return list.child(empty_state("No updates found"));
            }
            return list
                .children(
                    self.snapshot
                        .updates
                        .iter()
                        .take(self.visible)
                        .enumerate()
                        .map(|(index, update)| {
                            let key = update.installed.key.clone();
                            div()
                                .id(("update-row", index))
                                .flex()
                                .items_center()
                                .justify_between()
                                .mb_2()
                                .p_4()
                                .rounded_lg()
                                .border_1()
                                .border_color(rgb(BORDER))
                                .bg(rgb(PANEL))
                                .child(
                                    div()
                                        .flex()
                                        .flex_col()
                                        .gap_1()
                                        .child(
                                            div()
                                                .font_weight(gpui::FontWeight::SEMIBOLD)
                                                .child(update.installed.name.clone()),
                                        )
                                        .child(div().text_sm().text_color(rgb(MUTED)).child(
                                            format!(
                                                "{} → {} · {}",
                                                update.installed.version,
                                                update.available,
                                                key.label()
                                            ),
                                        )),
                                )
                                .child(
                                    Button::new("update")
                                        .primary()
                                        .label("Update")
                                        .disabled(self.working)
                                        .on_click(cx.listener(move |view, _, _, cx| {
                                            view.package_action(key.clone(), Operation::Update, cx)
                                        })),
                                )
                        }),
                )
                .when(self.snapshot.updates.len() > self.visible, |list| {
                    list.child(more(cx))
                });
        }
        let products = self.snapshot.products.iter().filter(|product| {
            self.filter
                .is_none_or(|kind| product.offers.iter().any(|offer| offer.kind == kind))
        });
        let total = products.clone().count();
        if total == 0 {
            return list.child(empty_state(if self.page == Page::Explore {
                "No matching software"
            } else {
                "No installations found"
            }));
        }
        for (row, product) in products.take(self.visible).enumerate() {
            list = if self.page == Page::Explore {
                list.child(self.explore_row(product, row, cx))
            } else {
                list.child(self.installed_row(product, row, cx))
            };
        }
        list.when(total > self.visible, |list| list.child(more(cx)))
    }

    fn review(&self, pending: Pending, cx: &Context<Self>) -> impl IntoElement {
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
            .border_color(rgb(BORDER))
            .bg(rgb(PANEL))
            .child(
                div()
                    .text_lg()
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .child(title),
            )
            .child(div().text_sm().text_color(rgb(MUTED)).child(copy))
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
            .border_color(rgb(BORDER))
            .bg(rgb(PANEL))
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
                            .text_sm()
                            .text_color(rgb(if self.working { ACCENT } else { MUTED }))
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
                        .max_h(px(155.))
                        .border_t_1()
                        .border_color(rgb(BORDER))
                        .px_3()
                        .py_2()
                        .text_xs()
                        .text_color(rgb(MUTED))
                        .children(
                            self.logs
                                .iter()
                                .rev()
                                .map(|message| div().child(message.clone())),
                        )
                        .children(
                            messages
                                .into_iter()
                                .map(|message| div().text_color(rgb(WARNING)).child(message)),
                        ),
                )
            })
    }
}

impl Render for StoreView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .size_full()
            .flex()
            .font_family(SharedString::from("Inter"))
            .bg(rgb(BG))
            .text_color(rgb(TEXT))
            .child(self.sidebar(cx))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .p_6()
                    .gap_4()
                    .child(self.header(cx))
                    .when_some(self.pending.clone(), |layout, pending| {
                        layout.child(self.review(pending, cx))
                    })
                    .child(self.results(cx))
                    .when(
                        self.status.is_some() || !self.snapshot.messages.is_empty(),
                        |layout| layout.child(self.activity(cx)),
                    ),
            )
    }
}

fn item_shell(row: usize, product: &Product) -> gpui::Stateful<gpui::Div> {
    let offer = product.preferred();
    let icon = match offer.kind {
        Kind::Desktop => IconName::LayoutDashboard,
        Kind::CommandLine => IconName::SquareTerminal,
        Kind::Library => IconName::BookOpen,
        Kind::Driver => IconName::Settings2,
        Kind::Runtime | Kind::Sdk => IconName::Frame,
        Kind::Package => IconName::Inbox,
    };
    let icon_slot = div()
        .size(px(42.))
        .rounded_md()
        .flex_shrink_0()
        .flex()
        .items_center()
        .justify_center()
        .bg(rgb(0x342c4e))
        .text_color(rgb(ACCENT));
    let summary = product
        .offers
        .iter()
        .find(|offer| !offer.summary.is_empty())
        .map_or_else(
            || offer.kind.label().to_owned(),
            |offer| offer.summary.clone(),
        );
    div()
        .id(("product", row))
        .flex()
        .items_center()
        .gap_3()
        .justify_between()
        .mb_2()
        .p_3()
        .rounded_lg()
        .border_1()
        .border_color(rgb(BORDER))
        .bg(rgb(PANEL))
        .child(if let Some(path) = product.icon() {
            icon_slot.child(img(path.clone()).size(px(32.)))
        } else {
            icon_slot.child(Icon::new(icon).size(px(20.)))
        })
        .child(
            div()
                .min_w_0()
                .flex_1()
                .flex()
                .flex_col()
                .gap_1()
                .child(
                    div()
                        .truncate()
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .child(offer.name.clone()),
                )
                .child(
                    div()
                        .truncate()
                        .text_xs()
                        .text_color(rgb(MUTED))
                        .child(summary),
                ),
        )
}

fn empty_state(text: &'static str) -> impl IntoElement {
    div()
        .flex()
        .items_center()
        .justify_center()
        .h(px(180.))
        .text_color(rgb(MUTED))
        .child(text)
}

fn more(cx: &Context<StoreView>) -> Button {
    Button::new("more")
        .outline()
        .label("Show more")
        .on_click(cx.listener(|view, _, _, cx| {
            view.visible += PAGE_SIZE;
            cx.notify();
        }))
}
