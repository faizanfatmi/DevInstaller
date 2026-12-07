use devinstaller::{
    catalog::{Offer, Product},
    providers::Update,
};
use gpui::{
    AnyElement, Corner, Div, FontWeight, ObjectFit, Pixels, StyledImage, div, img,
    linear_color_stop, linear_gradient, list, prelude::*, px, relative,
};
use gpui_component::{
    Disableable, Icon, IconName, Selectable, Sizable,
    button::{Button, ButtonVariants},
    input::Input,
    menu::{DropdownMenu, PopupMenuItem},
    spinner::Spinner,
};

use super::{
    Backend, Context, Identity, Key, Kind, Operation, PAGE_SIZE, Page, Palette, Pending, StoreView,
};

const CONTENT_WIDTH: f32 = 1184.;

enum BrowserRow<'a> {
    Header,
    Catalog(&'a [usize]),
    Installed(usize),
    Update(usize),
    Message(&'static str, IconName),
    More,
}

impl StoreView {
    pub(super) fn storefront(&self, width: Pixels, cx: &mut Context<Self>) -> impl IntoElement {
        let palette = Palette::current(cx);
        let status = self.status.is_some() || !self.snapshot.messages.is_empty();
        div()
            .size_full()
            .flex()
            .flex_col()
            .bg(palette.background())
            .text_color(palette.text())
            .child(self.navigation(width, cx))
            .when_some(self.pending.clone(), |layout, pending| {
                layout.child(
                    content_column(CONTENT_WIDTH)
                        .pt_3()
                        .child(self.review(pending, cx)),
                )
            })
            .map(|layout| {
                if let Some(product) = &self.details {
                    layout.child(
                        div()
                            .id("detail-scroll")
                            .flex_1()
                            .min_h_0()
                            .overflow_hidden()
                            .track_scroll(&self.detail_scroll)
                            .on_scroll_wheel(
                                cx.listener(|view, event, _, cx| view.scroll_detail(event, cx)),
                            )
                            .child(
                                content_column(CONTENT_WIDTH)
                                    .py_6()
                                    .child(self.detail(product, cx)),
                            ),
                    )
                } else {
                    layout.child(self.browse_list(width, cx))
                }
            })
            .when(status, |layout| {
                layout.child(
                    content_column(CONTENT_WIDTH)
                        .pb_4()
                        .child(self.activity(cx)),
                )
            })
    }

    fn browse_list(&self, width: Pixels, cx: &Context<Self>) -> impl IntoElement {
        let page = self.page;
        let columns = if width >= px(1100.) {
            4
        } else if width >= px(880.) {
            3
        } else {
            2
        };
        let catalog = matches!(page, Page::Explore | Page::Search);
        let results = self.browse_results.clone();
        let total = if self.loading { 0 } else { results.len() };
        let shown = total.min(self.visible);
        let result_rows = if catalog {
            shown.div_ceil(columns)
        } else {
            shown
        };
        let count = 1 + result_rows.max(1) + usize::from(shown < total);
        let empty = if shown > 0 {
            None
        } else if self.loading {
            let label = if catalog {
                "Loading software…"
            } else {
                "Loading library…"
            };
            Some((label, IconName::LoaderCircle))
        } else {
            Some(match page {
                Page::Explore | Page::Search => ("No matching software", IconName::Search),
                Page::Installed => ("No matching installations", IconName::Inbox),
                Page::Updates if self.library_query.is_empty() => {
                    ("No updates found", IconName::CircleCheck)
                }
                Page::Updates => ("No matching updates", IconName::Search),
            })
        };

        let old_count = self.browse_scroll.item_count();
        if old_count > 2 && count > old_count {
            self.browse_scroll
                .splice(old_count - 1..old_count, count - old_count + 1);
        } else if old_count != count {
            self.browse_scroll.reset(count);
        }

        let weak = cx.weak_entity();
        list(self.browse_scroll.clone(), move |index, _, cx| {
            let row = if index == 0 {
                BrowserRow::Header
            } else if let Some((label, icon)) = &empty {
                BrowserRow::Message(label, icon.clone())
            } else if index > result_rows {
                BrowserRow::More
            } else {
                let offset = index - 1;
                match page {
                    Page::Explore | Page::Search => {
                        let start = offset * columns;
                        BrowserRow::Catalog(&results[start..(start + columns).min(shown)])
                    }
                    Page::Installed => BrowserRow::Installed(results[offset]),
                    Page::Updates => BrowserRow::Update(results[offset]),
                }
            };
            weak.update(cx, |view, cx| {
                view.browser_row(row, total, width, columns, cx)
            })
            .unwrap_or_else(|_| div().into_any_element())
        })
        .w_full()
        .flex_1()
        .min_h_0()
    }

    pub(super) fn refresh_browse_results(&mut self) {
        let indices = match self.page {
            Page::Explore | Page::Search => self.catalog_indices(),
            Page::Installed => self.filtered_installed().map(|(index, _)| index).collect(),
            Page::Updates => self.filtered_updates().map(|(index, _)| index).collect(),
        };
        self.browse_results = indices.into();
    }

    pub(super) fn refresh_featured_results(&mut self) {
        self.featured_results = self
            .snapshot
            .products
            .iter()
            .enumerate()
            .filter_map(|(index, product)| is_featured(product).then_some(index))
            .collect();
        self.featured_results.sort_by_cached_key(|&index| {
            let product = &self.snapshot.products[index];
            (product.icon().is_none(), discovery_priority(product))
        });
        self.featured_results.truncate(6);
    }

    fn browser_row(
        &self,
        row: BrowserRow<'_>,
        total: usize,
        width: Pixels,
        columns: usize,
        cx: &Context<Self>,
    ) -> AnyElement {
        let is_library = matches!(self.page, Page::Installed | Page::Updates);
        let palette = Palette::current(cx);
        let max_width = if is_library { 838. } else { CONTENT_WIDTH };
        let is_header = matches!(row, BrowserRow::Header);
        let content = match row {
            BrowserRow::Header if is_library => self.library_header(total, cx).into_any_element(),
            BrowserRow::Header => self.catalog_header(width, total, cx).into_any_element(),
            BrowserRow::Catalog(indices) => div()
                .flex()
                .gap_3()
                .children((0..columns).map(|column| {
                    div()
                        .flex_1()
                        .min_w_0()
                        .when_some(indices.get(column), |slot, &index| {
                            if let Some(product) = self.snapshot.products.get(index) {
                                slot.child(self.catalog_card(product, index, cx))
                            } else {
                                slot
                            }
                        })
                }))
                .into_any_element(),
            BrowserRow::Installed(index) => self.snapshot.products.get(index).map_or_else(
                || div().into_any_element(),
                |product| self.installed_row(index, product, cx),
            ),
            BrowserRow::Update(index) => self.snapshot.updates.get(index).map_or_else(
                || div().into_any_element(),
                |update| self.update_row(index, update, cx),
            ),
            BrowserRow::Message(label, icon) => empty(palette, label, icon).into_any_element(),
            BrowserRow::More => show_more(cx).into_any_element(),
        };
        // A full-width list item with its content centered at the reading width.
        div()
            .w_full()
            .child(
                content_column(max_width)
                    .when(is_header, |column| column.pt_6())
                    .pb_3()
                    .child(content),
            )
            .into_any_element()
    }

    fn navigation(&self, width: Pixels, cx: &Context<Self>) -> impl IntoElement {
        let palette = Palette::current(cx);
        let compact = width < px(850.);
        let library = matches!(self.page, Page::Installed | Page::Updates);
        let edges = if compact { 130. } else { 218. };
        div()
            .w_full()
            .flex_shrink_0()
            .border_b_1()
            .border_color(palette.border())
            .bg(palette.chrome())
            .child(
                div()
                    .w_full()
                    .max_w(px(CONTENT_WIDTH + 72.))
                    .mx_auto()
                    .px_6()
                    .h(px(62.))
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .child(
                        div()
                            .w(px(edges))
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(img("branding/logo.png").size(px(30.)).rounded(px(8.)))
                            .child(
                                div()
                                    .text_sm()
                                    .font_weight(FontWeight::BOLD)
                                    .child("DevInstaller"),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_1()
                            .p_1()
                            .rounded_full()
                            .bg(palette.background())
                            .children(
                                [
                                    (
                                        Page::Explore,
                                        "Explore",
                                        IconName::LayoutDashboard,
                                        self.page == Page::Explore,
                                    ),
                                    (Page::Installed, "Library", IconName::Inbox, library),
                                    (
                                        Page::Search,
                                        "Search",
                                        IconName::Search,
                                        self.page == Page::Search,
                                    ),
                                ]
                                .into_iter()
                                .map(
                                    |(page, label, icon, active)| {
                                        Button::new(label)
                                            .ghost()
                                            .rounded(px(999.))
                                            .icon(icon)
                                            .label(label)
                                            .selected(active)
                                            .on_click(cx.listener(move |view, _, window, cx| {
                                                view.navigate(page, cx);
                                                if page == Page::Search {
                                                    view.input.update(cx, |state, cx| {
                                                        state.focus(window, cx)
                                                    });
                                                }
                                            }))
                                    },
                                ),
                            ),
                    )
                    .child(
                        div()
                            .w(px(edges))
                            .flex()
                            .items_center()
                            .justify_end()
                            .gap_2()
                            .child(
                                Button::new("refresh")
                                    .ghost()
                                    .rounded(px(999.))
                                    .icon(Icon::empty().path("icons/refresh.svg"))
                                    .tooltip("Refresh")
                                    .loading(self.loading && self.details.is_some())
                                    .disabled(self.loading || self.working)
                                    .on_click(cx.listener(|view, _, _, cx| {
                                        if view.store.is_none() {
                                            view.connect(cx);
                                        } else {
                                            view.load(cx);
                                        }
                                    })),
                            )
                            .child(
                                Button::new("local")
                                    .outline()
                                    .rounded(px(999.))
                                    .icon(IconName::Plus)
                                    .when(!compact, |button| button.label("Install from file"))
                                    .tooltip("Install from file")
                                    .disabled(self.working || self.store.is_none())
                                    .on_click(cx.listener(|view, _, _, cx| view.choose_local(cx))),
                            ),
                    ),
            )
    }

    fn catalog_indices(&self) -> Vec<usize> {
        let mut indices: Vec<_> = self
            .snapshot
            .products
            .iter()
            .enumerate()
            .filter(|(_, product)| {
                self.filter.is_none_or(|kind| {
                    if kind == Kind::Desktop {
                        product.offers.iter().any(|offer| offer.kind.is_app())
                    } else if kind == Kind::Package {
                        catalog_kind(product) == Kind::Package
                    } else {
                        product.offers.iter().any(|offer| offer.kind == kind)
                    }
                })
            })
            .map(|(index, _)| index)
            .collect();
        if self.page == Page::Explore {
            indices.sort_by_cached_key(|&index| discovery_priority(&self.snapshot.products[index]));
        }
        indices
    }

    fn catalog_header(&self, width: Pixels, total: usize, cx: &Context<Self>) -> impl IntoElement {
        let palette = Palette::current(cx);
        let explore = self.page == Page::Explore;
        let featured = self
            .featured_results
            .get(self.featured_index % self.featured_results.len().max(1))
            .and_then(|&index| self.snapshot.products.get(index));
        div()
            .flex()
            .flex_col()
            .gap_5()
            .when(explore, |layout| {
                layout.child(self.feature(featured, width, cx))
            })
            .when(!explore, |layout| {
                layout.child(
                    div()
                        .w_full()
                        .max_w(px(700.))
                        .mx_auto()
                        .flex()
                        .flex_col()
                        .gap_3()
                        .child(page_title("Search software"))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap_2()
                                .child(
                                    Input::new(&self.input)
                                        .flex_1()
                                        .min_w_0()
                                        .w(px(0.))
                                        .prefix(Icon::new(IconName::Search))
                                        .cleanable(true),
                                )
                                .child(
                                    primary("search-submit", "Search")
                                        .on_click(cx.listener(|view, _, _, cx| view.search(cx))),
                                ),
                        ),
                )
            })
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_3()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap_3()
                            .child(section_title(if explore {
                                "Browse software"
                            } else {
                                "Search results"
                            }))
                            .when(!self.loading && total != 0, |heading| {
                                heading.child(
                                    div()
                                        .text_sm()
                                        .text_color(palette.muted())
                                        .child(format!("{total} results")),
                                )
                            }),
                    )
                    .child(self.filters(cx)),
            )
    }

    fn filters(&self, cx: &Context<Self>) -> impl IntoElement {
        div().flex().flex_wrap().items_center().gap_1().children(
            [
                (None, "All software"),
                (Some(Kind::Desktop), "Apps"),
                (Some(Kind::Library), "Libraries"),
                (Some(Kind::Driver), "Drivers"),
                (Some(Kind::Runtime), "Runtimes"),
                (Some(Kind::Sdk), "SDKs"),
                (Some(Kind::Package), "Packages"),
            ]
            .into_iter()
            .map(|(filter, label)| {
                let selected = self.filter == filter;
                Button::new(label)
                    .small()
                    .ghost()
                    .rounded(px(999.))
                    .label(label)
                    .selected(selected)
                    .on_click(cx.listener(move |view, _, _, cx| {
                        view.filter = filter;
                        view.reset_scroll();
                        view.refresh_browse_results();
                        view.visible = PAGE_SIZE;
                        cx.notify();
                    }))
            }),
        )
    }

    fn feature(
        &self,
        product: Option<&Product>,
        width: Pixels,
        cx: &Context<Self>,
    ) -> impl IntoElement {
        let palette = Palette::current(cx);
        let title = product.map_or("Explore software", product_name);
        let summary = product.map_or_else(
            || "Find desktop apps, command-line tools, and system packages.".to_owned(),
            |product| best_summary(product).to_owned(),
        );
        let featured = product.cloned();
        div()
            .relative()
            .w_full()
            .overflow_hidden()
            .rounded(px(22.))
            .border_1()
            .border_color(palette.tone(0xd7e1f8, 0x414141))
            .bg(linear_gradient(
                115.,
                linear_color_stop(palette.tone(0xe9e8ff, 0x303030), 0.),
                linear_color_stop(palette.tone(0xe0efff, 0x282828), 1.),
            ))
            .child(
                div()
                    .w_full()
                    .min_h(px(242.))
                    .flex()
                    .items_center()
                    .gap_5()
                    .px_7()
                    .py_6()
                    .child(
                        div()
                            .min_w_0()
                            .when(width >= px(780.), |column| column.w(relative(0.44)))
                            .flex()
                            .flex_col()
                            .items_start()
                            .gap_3()
                            .when_some(product, |column, product| {
                                column.child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap_2()
                                        .text_xs()
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(palette.accent())
                                        .child(Icon::new(IconName::Star).size(px(14.)))
                                        .child(format!(
                                            "Featured · {}",
                                            catalog_kind(product).label()
                                        )),
                                )
                            })
                            .child(
                                div()
                                    .text_size(px(39.))
                                    .font_weight(FontWeight::BOLD)
                                    .child(title.to_owned()),
                            )
                            .child(
                                div()
                                    .text_sm()
                                    .text_color(palette.tone(0x1b2b4c, 0xdcdcdc))
                                    .child(summary),
                            )
                            .child(
                                primary(
                                    "featured-detail",
                                    if product.is_some() {
                                        "View software"
                                    } else {
                                        "Search catalog"
                                    },
                                )
                                .icon(IconName::ArrowRight)
                                .on_click(cx.listener(
                                    move |view, _, window, cx| {
                                        if let Some(product) = &featured {
                                            view.open_details(product.clone(), cx);
                                        } else {
                                            view.navigate(Page::Search, cx);
                                            view.input
                                                .update(cx, |state, cx| state.focus(window, cx));
                                        }
                                    },
                                )),
                            ),
                    )
                    .when(width >= px(780.), |layout| {
                        layout.child(feature_art(palette, product))
                    }),
            )
            .when(self.feature_count() > 1, |banner| {
                banner.child(
                    div()
                        .absolute()
                        .right_4()
                        .bottom_3()
                        .flex()
                        .gap_1()
                        .child(
                            Button::new("previous-feature")
                                .small()
                                .outline()
                                .rounded(px(999.))
                                .icon(IconName::ChevronLeft)
                                .tooltip("Previous feature")
                                .on_click(cx.listener(|view, _, _, cx| {
                                    let count = view.feature_count().max(1);
                                    view.featured_index =
                                        (view.featured_index % count + count - 1) % count;
                                    cx.notify();
                                })),
                        )
                        .child(
                            Button::new("next-feature")
                                .small()
                                .outline()
                                .rounded(px(999.))
                                .icon(IconName::ChevronRight)
                                .tooltip("Next feature")
                                .on_click(cx.listener(|view, _, _, cx| {
                                    view.featured_index =
                                        (view.featured_index + 1) % view.feature_count().max(1);
                                    cx.notify();
                                })),
                        ),
                )
            })
    }

    fn feature_count(&self) -> usize {
        self.featured_results.len()
    }

    fn open_details(&mut self, product: Product, cx: &mut Context<Self>) {
        self.details = Some(product);
        self.reset_scroll();
        self.screenshot_index = 0;
        self.resolve_detail_sources(cx);
        cx.notify();
    }

    fn catalog_card(
        &self,
        product: &Product,
        index: usize,
        cx: &Context<Self>,
    ) -> impl IntoElement {
        let palette = Palette::current(cx);
        let generation = self.generation;
        let installed = self.installed.contains_product(product);
        surface(palette)
            .id(("catalog-card", index))
            .cursor_pointer()
            .focusable()
            .tab_stop(true)
            .focus(|card| card.border_color(palette.focus_ring()))
            .hover(|card| {
                card.border_color(palette.tone(0xb1c7ea, 0x5d5d5d))
                    .bg(palette.tone(0xfbfcff, 0x303030))
            })
            .on_click(cx.listener(move |view, _, _, cx| {
                if view.generation == generation
                    && let Some(product) = view.snapshot.products.get(index)
                {
                    view.open_details(product.clone(), cx);
                }
            }))
            .min_w_0()
            .min_h(px(102.))
            .p_3()
            .flex()
            .items_start()
            .gap_3()
            .child(software_icon(palette, product, 47.))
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
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(product_name(product).to_owned()),
                    )
                    .child(
                        div()
                            .truncate()
                            .text_xs()
                            .text_color(palette.muted())
                            .child(best_summary(product).to_owned()),
                    )
                    .child(if installed {
                        badge(palette, "Installed", true).into_any_element()
                    } else if product.offers.len() > 1 {
                        badge(palette, format!("{} sources", product.offers.len()), false)
                            .into_any_element()
                    } else {
                        div()
                            .text_xs()
                            .text_color(palette.muted())
                            .child(catalog_kind(product).label())
                            .into_any_element()
                    }),
            )
    }

    fn library_header(&self, total: usize, cx: &Context<Self>) -> impl IntoElement {
        let palette = Palette::current(cx);
        let updates = self.page == Page::Updates;
        let title = match (updates, self.library_query.is_empty()) {
            (true, true) => format!("{} available updates", self.snapshot.updates.len()),
            (true, false) => format!("{} of {} updates", total, self.snapshot.updates.len()),
            (false, true) => format!("{} installed packages", self.snapshot.products.len()),
            (false, false) => format!(
                "{} of {} installed packages",
                total,
                self.snapshot.products.len()
            ),
        };
        div()
            .w_full()
            .max_w(px(790.))
            .mx_auto()
            .flex()
            .flex_col()
            .gap_5()
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_3()
                    .child(page_title("Library"))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_1()
                            .p_1()
                            .rounded_full()
                            .bg(palette.selected())
                            .children(
                                [(Page::Installed, "Installed"), (Page::Updates, "Updates")]
                                    .into_iter()
                                    .map(|(page, label)| {
                                        Button::new(label)
                                            .rounded(px(999.))
                                            .ghost()
                                            .label(label)
                                            .selected(page == self.page)
                                            .on_click(cx.listener(move |view, _, _, cx| {
                                                view.navigate(page, cx)
                                            }))
                                    }),
                            ),
                    ),
            )
            .child(
                div().w_full().min_w_0().child(
                    Input::new(&self.library_input)
                        .w_full()
                        .min_w_0()
                        .prefix(Icon::new(IconName::Search))
                        .cleanable(true),
                ),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_3()
                    .child(section_title(if self.loading {
                        if updates {
                            "Updates"
                        } else {
                            "Installed software"
                        }
                    } else {
                        &title
                    }))
                    .when(updates && !self.snapshot.updates.is_empty(), |header| {
                        header.child(
                            primary("update-all", "Update all")
                                .disabled(self.loading || self.working)
                                .on_click(cx.listener(|view, _, _, cx| {
                                    let actions = view
                                        .snapshot
                                        .updates
                                        .iter()
                                        .map(|update| {
                                            (update.installed.key.clone(), Operation::Update)
                                        })
                                        .collect();
                                    view.pending = Some(Pending::Packages(actions));
                                    cx.notify();
                                })),
                        )
                    }),
            )
    }

    fn filtered_updates(&self) -> impl Iterator<Item = (usize, &Update)> {
        self.snapshot
            .updates
            .iter()
            .enumerate()
            .filter(|(_, update)| {
                self.library_query.is_empty()
                    || update.installed.matches(&self.library_query)
                    || update
                        .available
                        .to_lowercase()
                        .contains(&self.library_query)
                    || update
                        .installed
                        .key
                        .label()
                        .to_lowercase()
                        .contains(&self.library_query)
            })
    }

    fn filtered_installed(&self) -> impl Iterator<Item = (usize, &Product)> {
        self.snapshot
            .products
            .iter()
            .enumerate()
            .filter(|(_, product)| {
                self.library_query.is_empty()
                    || product_name(product)
                        .to_lowercase()
                        .contains(&self.library_query)
                    || product
                        .offers
                        .iter()
                        .any(|offer| offer.matches(&self.library_query))
            })
    }

    fn update_row(&self, index: usize, update: &Update, cx: &Context<Self>) -> AnyElement {
        let palette = Palette::current(cx);
        let key = update.installed.key.clone();
        surface(palette)
            .id(("update", index))
            .flex()
            .items_center()
            .gap_3()
            .p_3()
            .child(offer_icon(palette, &update.installed, 44.))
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
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(update.installed.name.clone()),
                    )
                    .child(div().text_sm().text_color(palette.muted()).child(format!(
                        "{} → {} · {}",
                        update.installed.version,
                        update.available,
                        key.label()
                    ))),
            )
            .child(
                primary("update", "Update")
                    .disabled(self.working)
                    .on_click(cx.listener(move |view, _, _, cx| {
                        view.package_action(key.clone(), Operation::Update, cx)
                    })),
            )
            .into_any_element()
    }

    fn installed_row(&self, index: usize, product: &Product, cx: &Context<Self>) -> AnyElement {
        let palette = Palette::current(cx);
        let details = product.clone();
        surface(palette)
            .id(("installed", index))
            .flex()
            .items_center()
            .gap_3()
            .p_4()
            .child(software_icon(palette, product, 46.))
            .child(
                div()
                    .min_w_0()
                    .flex_1()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(
                        Button::new("installed-detail")
                            .ghost()
                            .compact()
                            .label(product_name(product).to_owned())
                            .justify_start()
                            .on_click(cx.listener(move |view, _, _, cx| {
                                view.open_details(details.clone(), cx)
                            })),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(palette.muted())
                            .truncate()
                            .child(offer_version(product.preferred())),
                    ),
            )
            .child(
                div().flex().flex_col().gap_1().children(
                    product
                        .offers
                        .iter()
                        .enumerate()
                        .map(|(index, offer)| self.installed_action(index, offer, cx)),
                ),
            )
            .into_any_element()
    }

    fn is_installed(&self, choice: &Key) -> bool {
        self.installed.contains(choice)
    }

    fn installed_action(
        &self,
        index: usize,
        offer: &Offer,
        cx: &Context<Self>,
    ) -> impl IntoElement {
        let palette = Palette::current(cx);
        let key = offer.key.clone();
        let removable = self.removable.contains(&key);
        div()
            .flex()
            .items_center()
            .justify_end()
            .gap_2()
            .child(
                div()
                    .text_xs()
                    .text_color(palette.muted())
                    .child(key.label()),
            )
            .when(removable, |row| {
                row.child(
                    Button::new(("remove", index))
                        .small()
                        .outline()
                        .rounded(px(999.))
                        .label("Uninstall")
                        .disabled(self.working)
                        .on_click(cx.listener(move |view, _, _, cx| {
                            view.package_action(key.clone(), Operation::Remove, cx)
                        })),
                )
            })
            .when(!removable, |row| {
                row.child(badge(palette, "Execution record", false))
            })
    }

    fn detail(&self, product: &Product, cx: &Context<Self>) -> impl IntoElement {
        let palette = Palette::current(cx);
        let selected = self
            .selected
            .get(&product.identity)
            .and_then(|key| product.offers.iter().find(|offer| offer.key == *key))
            .unwrap_or_else(|| product.preferred());
        let choice = selected.key.clone();
        let version = (!selected.version.is_empty()).then(|| selected.version.clone());
        let in_library = self.page == Page::Installed;
        let screenshots = product_screenshots(product);
        div()
            .w_full()
            .max_w(px(920.))
            .mx_auto()
            .flex()
            .flex_col()
            .gap_5()
            .child(
                div().flex().items_center().gap_2().child(
                    Button::new("back")
                        .ghost()
                        .rounded(px(999.))
                        .icon(IconName::ArrowLeft)
                        .label(if in_library {
                            "Back to Library"
                        } else if self.page == Page::Search {
                            "Back to Search"
                        } else {
                            "Back to Explore"
                        })
                        .on_click(cx.listener(|view, _, _, cx| {
                            view.details = None;
                            view.scroll_motion = None;
                            view.pending = None;
                            cx.notify();
                        })),
                ),
            )
            .child(
                div()
                    .rounded(px(22.))
                    .p_6()
                    .border_1()
                    .border_color(palette.tone(0xd9e3f5, 0x414141))
                    .bg(linear_gradient(
                        110.,
                        linear_color_stop(palette.tone(0xe8ecfe, 0x303030), 0.),
                        linear_color_stop(palette.tone(0xeaf4fd, 0x282828), 1.),
                    ))
                    .flex()
                    .items_center()
                    .gap_4()
                    .child(software_icon(palette, product, 78.))
                    .child(
                        div()
                            .min_w_0()
                            .flex_1()
                            .flex()
                            .flex_col()
                            .gap_2()
                            .child(
                                div()
                                    .text_size(px(35.))
                                    .font_weight(FontWeight::BOLD)
                                    .child(product_name(product).to_owned()),
                            )
                            .child(
                                div()
                                    .text_sm()
                                    .text_color(palette.muted())
                                    .child(best_summary(product).to_owned()),
                            )
                            .when(
                                !in_library && self.installed.contains_product(product),
                                |heading| heading.child(badge(palette, "Installed", true)),
                            ),
                    )
                    .when(!in_library, |hero| {
                        hero.child(self.install_action(product, &choice, cx))
                    }),
            )
            .child(
                surface(palette)
                    .p_4()
                    .flex()
                    .flex_wrap()
                    .gap_3()
                    .child(fact(
                        palette,
                        "Type",
                        catalog_kind(product).label().to_owned(),
                    ))
                    .child(fact(
                        palette,
                        if in_library {
                            "Source"
                        } else {
                            "Selected source"
                        },
                        choice.label(),
                    ))
                    .when_some(version, |facts, version| {
                        facts.child(fact(palette, "Version", version))
                    }),
            )
            .when(!screenshots.is_empty(), |detail| {
                detail.child(self.screenshot_gallery(screenshots, cx))
            })
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(section_title(if in_library {
                        "Installed copies"
                    } else {
                        "Available sources"
                    }))
                    .children(product.offers.iter().enumerate().map(|(index, offer)| {
                        let installed = self.is_installed(&offer.key);
                        let key = offer.key.clone();
                        let id = product.identity.clone();
                        let selected = key == choice;
                        surface(palette)
                            .id(("offer", index))
                            .p_3()
                            .flex()
                            .items_center()
                            .gap_3()
                            .child(kind_tile(palette, offer.kind, 36.))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .flex()
                                    .flex_col()
                                    .gap_1()
                                    .child(
                                        div()
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .child(offer.key.label()),
                                    )
                                    .child(
                                        div()
                                            .text_xs()
                                            .truncate()
                                            .text_color(palette.muted())
                                            .child(offer_version(offer)),
                                    ),
                            )
                            .when(in_library, |row| {
                                row.child(self.installed_action(index, offer, cx))
                            })
                            .when_some(offer.unavailable.clone(), |row, reason| {
                                row.child(badge(palette, reason, false))
                            })
                            .when(!in_library, |row| {
                                row.when(installed, |row| {
                                    row.child(badge(palette, "Installed", true))
                                })
                                .when(
                                    product.offers.len() > 1,
                                    |row| {
                                        row.child(
                                            Button::new("select-offer")
                                                .small()
                                                .rounded(px(999.))
                                                .outline()
                                                .label(if selected {
                                                    "Selected"
                                                } else {
                                                    "Select source"
                                                })
                                                .disabled(selected)
                                                .on_click(cx.listener(move |view, _, _, cx| {
                                                    view.selected.insert(id.clone(), key.clone());
                                                    cx.notify();
                                                })),
                                        )
                                    },
                                )
                            })
                    })),
            )
    }

    fn screenshot_gallery(
        &self,
        screenshots: &[Screenshot],
        cx: &Context<Self>,
    ) -> impl IntoElement {
        let palette = Palette::current(cx);
        let index = self.screenshot_index % screenshots.len();
        let screenshot = &screenshots[index];
        let count = screenshots.len();
        div()
            .flex()
            .flex_col()
            .gap_2()
            .child(section_title("Screenshots"))
            .child(
                div()
                    .rounded(px(16.))
                    .bg(palette.tone(0xf5efe2, 0x181818))
                    .border_1()
                    .border_color(palette.tone(0xece3d0, 0x414141))
                    .p_4()
                    .flex()
                    .items_center()
                    .gap_3()
                    .justify_center()
                    .child(
                        Button::new("previous-screenshot")
                            .outline()
                            .rounded(px(999.))
                            .icon(IconName::ChevronLeft)
                            .tooltip("Previous screenshot")
                            .on_click(cx.listener(move |view, _, _, cx| {
                                view.screenshot_index = (view.screenshot_index + count - 1) % count;
                                cx.notify();
                            })),
                    )
                    .child(
                        img(screenshot.asset)
                            .w_full()
                            .h(px(312.))
                            .min_w_0()
                            .object_fit(ObjectFit::Contain)
                            .rounded(px(9.)),
                    )
                    .child(
                        Button::new("next-screenshot")
                            .outline()
                            .rounded(px(999.))
                            .icon(IconName::ChevronRight)
                            .tooltip("Next screenshot")
                            .on_click(cx.listener(move |view, _, _, cx| {
                                view.screenshot_index = (view.screenshot_index + 1) % count;
                                cx.notify();
                            })),
                    ),
            )
            .child(
                div()
                    .text_xs()
                    .text_color(palette.muted())
                    .child(screenshot.credit),
            )
    }

    fn install_action(&self, product: &Product, choice: &Key, cx: &Context<Self>) -> AnyElement {
        let busy = self.loading || self.resolving_sources || self.working;
        let id = product.identity.clone();
        let can_install = product
            .offers
            .iter()
            .any(|offer| offer.unavailable.is_none() && !self.is_installed(&offer.key));
        let label = if self.resolving_sources {
            "Checking sources…"
        } else if can_install {
            "Install"
        } else if product
            .offers
            .iter()
            .any(|offer| self.is_installed(&offer.key))
        {
            "Installed"
        } else {
            "Unavailable"
        };
        let install = primary("install", label).loading(self.resolving_sources);
        if product.offers.len() == 1 {
            let key = choice.clone();
            return install
                .disabled(busy || !can_install)
                .on_click(cx.listener(move |view, _, _, cx| {
                    view.install_from(&id, &key, cx);
                }))
                .into_any_element();
        }

        let weak = cx.weak_entity();
        let sources = product
            .offers
            .iter()
            .map(|offer| {
                let key = &offer.key;
                let installed = self.is_installed(key);
                let label = if installed {
                    format!("{} · Installed", key.label())
                } else if let Some(reason) = &offer.unavailable {
                    format!("{} · {reason}", key.label())
                } else if offer.version.is_empty() {
                    format!("Install from {}", key.label())
                } else {
                    format!("Install from {} · {}", key.label(), offer.version)
                };
                let label = if key.backend == Backend::Flatpak
                    && let Some(variant) = key.id.splitn(3, '/').nth(2)
                {
                    format!("{label} · {variant}")
                } else {
                    label
                };
                (
                    key.clone(),
                    label,
                    installed,
                    installed || offer.unavailable.is_some(),
                )
            })
            .collect::<Vec<_>>();
        install
            .disabled(busy)
            .dropdown_caret(true)
            .dropdown_menu_with_anchor(Corner::TopRight, move |mut menu, _, _| {
                for (key, label, installed, disabled) in &sources {
                    let (weak, id, key) = (weak.clone(), id.clone(), key.clone());
                    menu = menu.item(
                        PopupMenuItem::new(label.clone())
                            .disabled(*disabled)
                            .checked(*installed)
                            .on_click(move |_, _, cx| {
                                let _ = weak.update(cx, |view, cx| {
                                    view.install_from(&id, &key, cx);
                                });
                            }),
                    );
                }
                menu
            })
            .into_any_element()
    }

    fn install_from(&mut self, id: &Identity, key: &Key, cx: &mut Context<Self>) {
        if self.loading
            || self.working
            || self.resolving_sources
            || self.is_installed(key)
            || !self.details.as_ref().is_some_and(|product| {
                product.identity == *id
                    && product
                        .offers
                        .iter()
                        .any(|offer| offer.key == *key && offer.unavailable.is_none())
            })
        {
            return;
        }
        self.selected.insert(id.clone(), key.clone());
        self.package_action(key.clone(), Operation::Install, cx);
    }
}

fn content_column(width: f32) -> Div {
    div().w_full().max_w(px(width)).mx_auto().px_6()
}

fn surface(palette: Palette) -> Div {
    div()
        .rounded(px(14.))
        .border_1()
        .border_color(palette.border())
        .bg(palette.surface())
}

fn primary(id: &'static str, label: &'static str) -> Button {
    Button::new(id).primary().rounded(px(999.)).label(label)
}

fn page_title(title: &str) -> Div {
    div()
        .text_size(px(31.))
        .font_weight(FontWeight::BOLD)
        .child(title.to_owned())
}

fn section_title(title: &str) -> Div {
    div()
        .text_lg()
        .font_weight(FontWeight::SEMIBOLD)
        .child(title.to_owned())
}

fn badge(palette: Palette, text: impl Into<gpui::SharedString>, installed: bool) -> Div {
    div().flex().child(
        div()
            .flex()
            .items_center()
            .gap_1()
            .rounded_full()
            .px_2()
            .py(px(2.))
            .text_xs()
            .font_weight(FontWeight::MEDIUM)
            .bg(if installed {
                palette.tone(0xe7f5ed, 0x383838)
            } else {
                palette.accent_surface()
            })
            .text_color(if installed {
                palette.tone(0x126849, 0xdcdcdc)
            } else {
                palette.accent()
            })
            .when(installed, |label| {
                label.child(Icon::new(IconName::CircleCheck).size(px(12.)))
            })
            .child(text.into()),
    )
}

fn fact(palette: Palette, label: &'static str, text: String) -> Div {
    div()
        .min_w(px(142.))
        .flex()
        .flex_1()
        .flex_col()
        .gap_1()
        .px_2()
        .child(div().text_xs().text_color(palette.muted()).child(label))
        .child(
            div()
                .text_sm()
                .font_weight(FontWeight::SEMIBOLD)
                .child(text),
        )
}

fn empty(palette: Palette, title: &'static str, icon: IconName) -> Div {
    let indicator = match icon {
        IconName::LoaderCircle => Spinner::new()
            .icon(IconName::LoaderCircle)
            .with_size(px(23.))
            .into_any_element(),
        icon => Icon::new(icon).size(px(23.)).into_any_element(),
    };
    surface(palette)
        .h(px(150.))
        .flex()
        .flex_col()
        .gap_3()
        .items_center()
        .justify_center()
        .text_color(palette.muted())
        .child(indicator)
        .child(title)
}

fn show_more(cx: &Context<StoreView>) -> Div {
    div().flex().justify_center().pt_3().child(
        Button::new("more")
            .outline()
            .rounded(px(999.))
            .label("Show more")
            .on_click(cx.listener(|view, _, _, cx| {
                view.visible += PAGE_SIZE;
                cx.notify();
            })),
    )
}

fn feature_art(palette: Palette, product: Option<&Product>) -> Div {
    if let Some(screenshot) = product.and_then(|product| product_screenshots(product).first()) {
        return div()
            .w(relative(0.56))
            .max_w(px(580.))
            .min_w(px(300.))
            .flex()
            .justify_center()
            .pr_8()
            .child(
                img(screenshot.asset)
                    .w_full()
                    .h(px(208.))
                    .object_fit(ObjectFit::Contain),
            );
    }
    let name = product.map_or("DevInstaller", product_name);
    let kind = product.map_or(Kind::Package, catalog_kind);
    let body = div()
        .flex()
        .flex_col()
        .gap_2()
        .p_4()
        .text_color(palette.tone(0x1b2b4c, 0xdcdcdc))
        .child(
            div()
                .text_xs()
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(palette.accent())
                .child("Available sources"),
        );
    let body = if let Some(product) = product {
        body.children(
            product
                .offers
                .iter()
                .take(3)
                .enumerate()
                .map(|(index, offer)| {
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .rounded(px(7.))
                        .bg(if index == 0 {
                            palette.accent_surface()
                        } else {
                            palette.background()
                        })
                        .px_2()
                        .py_1()
                        .text_xs()
                        .child(
                            Icon::new(if index == 0 {
                                IconName::CircleCheck
                            } else {
                                IconName::Inbox
                            })
                            .size(px(14.)),
                        )
                        .child(offer.key.label())
                        .child(div().flex_1())
                        .when(!offer.version.is_empty(), |row| {
                            row.child(
                                div()
                                    .text_color(palette.muted())
                                    .child(offer.version.clone()),
                            )
                        })
                }),
        )
    } else {
        body.child(div().text_sm().child("Discover packages for your system"))
    };
    div()
        .w(relative(0.56))
        .max_w(px(540.))
        .min_w(px(320.))
        .flex()
        .items_center()
        .justify_end()
        .gap_4()
        .pr_10()
        .child(div().flex_shrink_0().shadow_md().rounded(px(15.)).child(
            if let Some(product) = product {
                software_icon(palette, product, 75.)
            } else {
                kind_tile(palette, kind, 75.)
            },
        ))
        .child(
            div()
                .min_w_0()
                .flex_1()
                .overflow_hidden()
                .rounded(px(13.))
                .bg(palette.surface())
                .border_1()
                .border_color(palette.tone(0xcfdcf1, 0x414141))
                .shadow_md()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap_2()
                        .border_b_1()
                        .border_color(palette.border())
                        .bg(palette.tone(0xf6f8fe, 0x303030))
                        .px_3()
                        .py_2()
                        .child(
                            div()
                                .text_sm()
                                .font_weight(FontWeight::SEMIBOLD)
                                .child(name.to_owned()),
                        )
                        .child(
                            Icon::new(IconName::LayoutDashboard)
                                .size(px(15.))
                                .text_color(palette.accent()),
                        ),
                )
                .child(body),
        )
}

const APP_ARTWORK: [(&str, &str); 6] = [
    ("org.gimp.GIMP", "branding/gimp.png"),
    ("org.mozilla.firefox", "branding/firefox.png"),
    ("org.videolan.VLC", "branding/vlc.png"),
    ("org.blender.Blender", "branding/blender.png"),
    ("org.inkscape.Inkscape", "branding/inkscape.png"),
    ("io.neovim.nvim", "branding/neovim.png"),
];

struct Screenshot {
    asset: &'static str,
    credit: &'static str,
}

fn product_screenshots(product: &Product) -> &'static [Screenshot] {
    if component_id(product) == "org.gimp.GIMP" {
        &[
            Screenshot {
                asset: "branding/gimp-preview-1.png",
                credit: "ZeMarmot illustration by Aryeom · CC BY-SA 4.0",
            },
            Screenshot {
                asset: "branding/gimp-preview-2.png",
                credit: "Gull photograph by Iana · CC BY-SA 4.0",
            },
        ]
    } else {
        &[]
    }
}

pub(super) fn embedded_asset(path: &str) -> Option<&'static [u8]> {
    Some(match path {
        "icons/refresh.svg" => include_bytes!("../assets/refresh.svg"),
        "branding/logo.png" => include_bytes!("../logo.png"),
        "branding/neovim.png" => include_bytes!("../assets/neovim.png"),
        "branding/gimp.png" => include_bytes!("../assets/gimp.png"),
        "branding/gimp-preview-1.png" => include_bytes!("../assets/gimp-preview-1.png"),
        "branding/gimp-preview-2.png" => include_bytes!("../assets/gimp-preview-2.png"),
        "branding/vlc.png" => include_bytes!("../assets/vlc.png"),
        "branding/firefox.png" => include_bytes!("../assets/firefox.png"),
        "branding/blender.png" => include_bytes!("../assets/blender.png"),
        "branding/inkscape.png" => include_bytes!("../assets/inkscape.png"),
        "branding/bash.png" => include_bytes!("../assets/bash.png"),
        "branding/clang.png" => include_bytes!("../assets/clang.png"),
        "branding/cmake.png" => include_bytes!("../assets/cmake.png"),
        "branding/docker.png" => include_bytes!("../assets/docker.png"),
        "branding/gcc.png" => include_bytes!("../assets/gcc.png"),
        "branding/git.png" => include_bytes!("../assets/git.png"),
        "branding/go.png" => include_bytes!("../assets/go.png"),
        "branding/java.png" => include_bytes!("../assets/java.png"),
        "branding/mysql.png" => include_bytes!("../assets/mysql.png"),
        "branding/node.png" => include_bytes!("../assets/node.png"),
        "branding/postgres.png" => include_bytes!("../assets/postgres.png"),
        "branding/python.png" => include_bytes!("../assets/python.png"),
        "branding/redis.png" => include_bytes!("../assets/redis.png"),
        "branding/ruby.png" => include_bytes!("../assets/ruby.png"),
        "branding/rust.png" => include_bytes!("../assets/rust.png"),
        "branding/sqlite.png" => include_bytes!("../assets/sqlite.png"),
        _ => return None,
    })
}

fn component_id(product: &Product) -> &str {
    match &product.identity {
        Identity::Component(id) => id,
        Identity::Source(_) => "",
    }
}

fn is_featured(product: &Product) -> bool {
    catalog_kind(product).is_app()
}

fn discovery_priority(product: &Product) -> u8 {
    match catalog_kind(product) {
        Kind::Desktop => 0,
        Kind::CommandLine => 1,
        Kind::Package => 3,
        _ => 2,
    }
}

fn catalog_kind(product: &Product) -> Kind {
    display_offer(product).kind
}

fn product_name(product: &Product) -> &str {
    &display_offer(product).name
}

fn display_offer(product: &Product) -> &Offer {
    product
        .offers
        .iter()
        .find(|offer| offer.kind != Kind::Package)
        .unwrap_or_else(|| product.preferred())
}

fn best_summary(product: &Product) -> &str {
    let display = display_offer(product);
    if !display.summary.is_empty() {
        return &display.summary;
    }
    product
        .offers
        .iter()
        .find_map(|offer| (!offer.summary.is_empty()).then_some(offer.summary.as_str()))
        .unwrap_or_else(|| display.kind.label())
}

fn software_icon(palette: Palette, product: &Product, edge: f32) -> Div {
    let name = product_name(product);
    let artwork = APP_ARTWORK
        .iter()
        .find_map(|(id, asset)| (*id == component_id(product)).then_some(*asset));
    let path = product.offers.iter().find_map(|offer| offer.icon.as_ref());
    let source = path.map(|path| path.clone().into()).or_else(|| {
        artwork
            .or_else(|| product.offers.iter().find_map(package_artwork))
            .map(Into::into)
    });
    software_tile(palette, source, name, edge)
}

fn offer_icon(palette: Palette, offer: &Offer, edge: f32) -> Div {
    let source = offer
        .icon
        .as_ref()
        .map(|path| path.clone().into())
        .or_else(|| package_artwork(offer).map(Into::into));
    software_tile(palette, source, &offer.name, edge)
}

fn package_artwork(offer: &Offer) -> Option<&'static str> {
    Some(
        match offer.key.native_name().to_ascii_lowercase().as_str() {
            "bash" => "branding/bash.png",
            "clang" | "llvm.clang" => "branding/clang.png",
            "cmake" | "kitware.cmake" => "branding/cmake.png",
            "docker" | "docker-ce" | "docker.dockerdesktop" | "docker-desktop" => {
                "branding/docker.png"
            }
            "gcc" => "branding/gcc.png",
            "git" | "git.git" => "branding/git.png",
            "go" | "golang" | "go.go" => "branding/go.png",
            "jdk-openjdk" | "jre-openjdk" | "openjdk" | "openjdk-17-jdk" | "openjdk-21-jdk" => {
                "branding/java.png"
            }
            "mysql" | "mysql.server" | "mysql-server" => "branding/mysql.png",
            "node" | "nodejs" | "openjs.nodejs" | "openjs.nodejs.lts" => "branding/node.png",
            "postgresql" | "postgresql.postgresql" => "branding/postgres.png",
            "python" | "python3" => "branding/python.png",
            "redis" | "redis.redis" => "branding/redis.png",
            "ruby" | "rubyinstallerteam.ruby" => "branding/ruby.png",
            "rust" | "rustup" | "rustlang.rustup" => "branding/rust.png",
            "sqlite" | "sqlite3" | "sqlite.sqlite" => "branding/sqlite.png",
            _ => return None,
        },
    )
}

fn software_tile(
    palette: Palette,
    source: Option<gpui::ImageSource>,
    name: &str,
    edge: f32,
) -> Div {
    let mark = PackageMark::new(name, palette);
    if let Some(source) = source {
        let image_size = edge * 0.83;
        tile(edge, palette.surface()).child(
            img(source)
                .size(px(image_size))
                .object_fit(ObjectFit::Contain)
                .with_loading({
                    let mark = mark.clone();
                    move || mark.render(image_size).into_any_element()
                })
                .with_fallback(move || mark.render(image_size).into_any_element()),
        )
    } else {
        mark.render(edge)
    }
}

#[derive(Clone)]
struct PackageMark {
    initials: gpui::SharedString,
    tint: gpui::Rgba,
    ink: gpui::Rgba,
}

impl PackageMark {
    fn new(name: &str, palette: Palette) -> Self {
        let mut words = name
            .split(|ch: char| !ch.is_alphanumeric())
            .filter(|word| !word.is_empty());
        let first = words.next().unwrap_or("");
        let second = words
            .next()
            .and_then(|word| word.chars().next())
            .or_else(|| first.chars().nth(1));
        let initials: String = first
            .chars()
            .next()
            .into_iter()
            .chain(second)
            .flat_map(char::to_uppercase)
            .take(2)
            .collect();
        let swatches = [
            (0xe7edff, 0x383838, 0x4057a2),
            (0xdff3ec, 0x414141, 0x286a5b),
            (0xeee7ff, 0x343434, 0x69519c),
            (0xffecdc, 0x474747, 0x915020),
            (0xffe6ed, 0x3b3b3b, 0x8f4560),
            (0xdff2fb, 0x4a4a4a, 0x24637e),
        ];
        let hash = name.bytes().fold(2166136261u32, |hash, byte| {
            (hash ^ u32::from(byte)).wrapping_mul(16777619)
        });
        let (tint, tint_dark, ink) = swatches[hash as usize % swatches.len()];
        Self {
            initials: if initials.is_empty() {
                "•".into()
            } else {
                initials.into()
            },
            tint: palette.tone(tint, tint_dark),
            ink: palette.tone(ink, 0xededed),
        }
    }

    fn render(&self, edge: f32) -> Div {
        tile(edge, self.tint)
            .font_weight(FontWeight::BOLD)
            .text_size(px(edge * 0.34))
            .text_color(self.ink)
            .child(self.initials.clone())
    }
}

fn kind_tile(palette: Palette, kind: Kind, edge: f32) -> Div {
    let (icon, tint, ink) = match kind {
        Kind::Desktop => (
            IconName::LayoutDashboard,
            palette.tone(0xe7edff, 0x414141),
            palette.tone(0x4057a2, 0xededed),
        ),
        Kind::CommandLine => (
            IconName::SquareTerminal,
            palette.tone(0xdff3ec, 0x414141),
            palette.tone(0x286a5b, 0xededed),
        ),
        Kind::Library => (
            IconName::BookOpen,
            palette.tone(0xeee7ff, 0x414141),
            palette.tone(0x69519c, 0xededed),
        ),
        Kind::Driver => (
            IconName::Settings2,
            palette.tone(0xffecdc, 0x414141),
            palette.tone(0x915020, 0xededed),
        ),
        Kind::Runtime | Kind::Sdk => (
            IconName::Frame,
            palette.tone(0xffe6ed, 0x414141),
            palette.tone(0x8f4560, 0xededed),
        ),
        Kind::Package => (IconName::Inbox, palette.accent_surface(), palette.accent()),
    };
    tile(edge, tint)
        .text_color(ink)
        .child(Icon::new(icon).size(px(edge * 0.47)))
}

fn tile(edge: f32, tint: gpui::Rgba) -> Div {
    div()
        .size(px(edge))
        .flex_shrink_0()
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(edge * 0.24))
        .bg(tint)
}

fn offer_version(offer: &Offer) -> String {
    if offer.version.is_empty() {
        return offer.key.id.clone();
    }
    format!("{} · {}", offer.version, offer.key.id)
}
