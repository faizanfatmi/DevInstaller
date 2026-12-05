use devinstaller::{
    catalog::{Offer, Product},
    providers::Update,
};
use gpui::{
    AnyElement, Div, FontWeight, ObjectFit, Pixels, StyledImage, div, img, linear_color_stop,
    linear_gradient, prelude::*, px, relative,
};
use gpui_component::{
    Disableable, Icon, IconName, Selectable, Sizable,
    button::{Button, ButtonVariants, DropdownButton},
    input::Input,
    menu::PopupMenuItem,
};

use super::{
    Backend, Context, Identity, Key, Kind, Operation, PAGE_SIZE, Page, Palette, Pending, StoreView,
};

const CONTENT_WIDTH: f32 = 1184.;

impl StoreView {
    pub(super) fn storefront(&self, width: Pixels, cx: &mut Context<Self>) -> impl IntoElement {
        let palette = Palette::current(cx);
        let library = matches!(self.page, Page::Installed | Page::Updates);
        let status = self.status.is_some() || !self.snapshot.messages.is_empty();
        let route = match (self.page, self.details.is_some()) {
            (_, true) => "detail-scroll",
            (Page::Explore, false) => "explore-scroll",
            (Page::Search, false) => "search-scroll",
            (Page::Installed, false) => "installed-scroll",
            (Page::Updates, false) => "updates-scroll",
        };
        div()
            .size_full()
            .flex()
            .flex_col()
            .bg(palette.background())
            .text_color(palette.text())
            .child(self.navigation(width, cx))
            .child(
                div()
                    .id(route)
                    .flex_1()
                    .min_h_0()
                    .overflow_hidden()
                    .track_scroll(self.scroll_handle())
                    .on_scroll_wheel(cx.listener(|view, event, _, cx| view.scroll(event, cx)))
                    .child(
                        div()
                            .w_full()
                            .max_w(px(CONTENT_WIDTH))
                            .mx_auto()
                            .px_6()
                            .pt_6()
                            .pb_8()
                            .flex()
                            .flex_col()
                            .gap_5()
                            .when_some(self.pending.clone(), |content, pending| {
                                content.child(self.review(pending, cx))
                            })
                            .when(library && status, |content| {
                                content.child(
                                    div()
                                        .w_full()
                                        .max_w(px(790.))
                                        .mx_auto()
                                        .child(self.activity(cx)),
                                )
                            })
                            .map(|content| {
                                if let Some(product) = &self.details {
                                    content.child(self.detail(product, cx))
                                } else {
                                    content.child(match self.page {
                                        Page::Explore | Page::Search => {
                                            self.catalog_page(width, cx).into_any_element()
                                        }
                                        Page::Installed | Page::Updates => {
                                            self.library_page(cx).into_any_element()
                                        }
                                    })
                                }
                            }),
                    ),
            )
            .when(!library && status, |layout| {
                layout.child(
                    div()
                        .w_full()
                        .max_w(px(CONTENT_WIDTH))
                        .mx_auto()
                        .px_6()
                        .pb_4()
                        .child(self.activity(cx)),
                )
            })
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
            .bg(palette.surface())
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
                                    .icon(IconName::Redo2)
                                    .tooltip("Refresh")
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

    fn catalog_page(&self, width: Pixels, cx: &Context<Self>) -> impl IntoElement {
        let palette = Palette::current(cx);
        let explore = self.page == Page::Explore;
        let columns = if width >= px(1100.) {
            4
        } else if width >= px(880.) {
            3
        } else {
            2
        };
        let mut featured: Vec<_> = self
            .snapshot
            .products
            .iter()
            .filter(|product| is_featured(product))
            .collect();
        featured.sort_by_key(|product| discovery_priority(product));
        let featured = featured
            .get(self.featured_index % featured.len().max(1))
            .copied();
        let mut products: Vec<_> = self
            .snapshot
            .products
            .iter()
            .filter(|product| {
                self.filter.is_none_or(|kind| {
                    if kind == Kind::Package {
                        catalog_kind(product) == Kind::Package
                    } else {
                        catalog_kind(product) == kind
                            || product.offers.iter().any(|offer| offer.kind == kind)
                    }
                })
            })
            .collect();
        if explore {
            products.sort_by_key(|product| discovery_priority(product));
        }
        let total = products.len();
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
            .map(|layout| {
                if self.loading {
                    layout.child(empty(palette, "Loading software…", IconName::LoaderCircle))
                } else if total == 0 {
                    layout.child(empty(palette, "No matching software", IconName::Search))
                } else {
                    layout
                        .child(
                            div().grid().grid_cols(columns).gap_3().children(
                                products
                                    .into_iter()
                                    .take(self.visible)
                                    .enumerate()
                                    .map(|(row, product)| self.catalog_card(product, row, cx)),
                            ),
                        )
                        .when(total > self.visible, |layout| layout.child(show_more(cx)))
                }
            })
    }

    fn filters(&self, cx: &Context<Self>) -> impl IntoElement {
        div().flex().flex_wrap().items_center().gap_1().children(
            [
                (None, "All software"),
                (Some(Kind::Desktop), "Apps"),
                (Some(Kind::CommandLine), "Command line"),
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
            .border_color(palette.tone(0xd7e1f8, 0x384865))
            .bg(linear_gradient(
                115.,
                linear_color_stop(palette.tone(0xe9e8ff, 0x282641), 0.),
                linear_color_stop(palette.tone(0xe0efff, 0x243957), 1.),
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
                                    .text_color(palette.tone(0x1b2b4c, 0xdce8ff))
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
        self.snapshot
            .products
            .iter()
            .filter(|product| is_featured(product))
            .count()
    }

    fn open_details(&mut self, product: Product, cx: &mut Context<Self>) {
        self.details = Some(product);
        self.reset_scroll();
        self.screenshot_index = 0;
        cx.notify();
    }

    fn catalog_card(
        &self,
        product: &Product,
        index: usize,
        cx: &Context<Self>,
    ) -> impl IntoElement {
        let palette = Palette::current(cx);
        let detail = product.clone();
        let card_detail = detail.clone();
        let installed = product
            .offers
            .iter()
            .any(|offer| self.is_installed(&offer.key));
        surface(palette)
            .id(("catalog-card", index))
            .cursor_pointer()
            .hover(|card| {
                card.border_color(palette.tone(0xb1c7ea, 0x59709a))
                    .bg(palette.tone(0xfbfcff, 0x242e3d))
            })
            .on_click(cx.listener(move |view, _, _, cx| view.open_details(card_detail.clone(), cx)))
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
                        Button::new("open-software")
                            .ghost()
                            .compact()
                            .label(product_name(product).to_owned())
                            .max_w_full()
                            .overflow_hidden()
                            .justify_start()
                            .px_0()
                            .on_click(cx.listener(move |view, _, _, cx| {
                                view.open_details(detail.clone(), cx)
                            })),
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

    fn library_page(&self, cx: &Context<Self>) -> impl IntoElement {
        let palette = Palette::current(cx);
        let updates = self.page == Page::Updates;
        let title = match (updates, self.library_query.is_empty()) {
            (true, true) => format!("{} available updates", self.snapshot.updates.len()),
            (true, false) => format!(
                "{} of {} updates",
                self.filtered_updates().count(),
                self.snapshot.updates.len()
            ),
            (false, true) => format!("{} installed packages", self.snapshot.products.len()),
            (false, false) => format!(
                "{} of {} installed packages",
                self.filtered_installed().count(),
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
                        let actions = self
                            .snapshot
                            .updates
                            .iter()
                            .map(|update| (update.installed.key.clone(), Operation::Update))
                            .collect::<Vec<_>>();
                        header.child(
                            primary("update-all", "Update all")
                                .disabled(self.loading || self.working)
                                .on_click(cx.listener(move |view, _, _, cx| {
                                    view.pending = Some(Pending::Packages(actions.clone()));
                                    cx.notify();
                                })),
                        )
                    }),
            )
            .child(self.library_results(cx))
    }

    fn filtered_updates(&self) -> impl Iterator<Item = &Update> {
        self.snapshot.updates.iter().filter(|update| {
            update.installed.matches(&self.library_query)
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

    fn filtered_installed(&self) -> impl Iterator<Item = &Product> + Clone {
        self.snapshot.products.iter().filter(|product| {
            product_name(product)
                .to_lowercase()
                .contains(&self.library_query)
                || product
                    .offers
                    .iter()
                    .any(|offer| offer.matches(&self.library_query))
        })
    }

    fn library_results(&self, cx: &Context<Self>) -> impl IntoElement {
        let palette = Palette::current(cx);
        let list = div().flex().flex_col().gap_2();
        if self.loading {
            return list.child(empty(palette, "Loading library…", IconName::LoaderCircle));
        }
        if self.page == Page::Updates {
            let count = self.filtered_updates().count();
            if count == 0 {
                let message = if self.library_query.is_empty() {
                    "No updates found"
                } else {
                    "No matching updates"
                };
                return list.child(empty(palette, message, IconName::CircleCheck));
            }
            return list
                .children(self.filtered_updates().take(self.visible).enumerate().map(
                    |(index, update)| {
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
                                    .child(div().text_sm().text_color(palette.muted()).child(
                                        format!(
                                            "{} → {} · {}",
                                            update.installed.version,
                                            update.available,
                                            key.label()
                                        ),
                                    )),
                            )
                            .child(primary("update", "Update").disabled(self.working).on_click(
                                cx.listener(move |view, _, _, cx| {
                                    view.package_action(key.clone(), Operation::Update, cx)
                                }),
                            ))
                    },
                ))
                .when(count > self.visible, |list| list.child(show_more(cx)));
        }
        let products = self.filtered_installed();
        let total = products.clone().count();
        if total == 0 {
            return list.child(empty(palette, "No matching installations", IconName::Inbox));
        }
        list.children(
            products
                .take(self.visible)
                .enumerate()
                .map(|(index, product)| {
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
                }),
        )
        .when(total > self.visible, |list| list.child(show_more(cx)))
    }

    fn is_installed(&self, choice: &Key) -> bool {
        self.installed.contains(choice)
            || self.installed.iter().any(|key| {
                key.backend == choice.backend
                    && key.id == choice.id
                    && (matches!(key.backend, Backend::WinGet | Backend::PackageKit)
                        || key.origin.is_empty())
            })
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
        let installed = self.is_installed(&choice);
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
                    .border_color(palette.tone(0xd9e3f5, 0x3b4e69))
                    .bg(linear_gradient(
                        110.,
                        linear_color_stop(palette.tone(0xe8ecfe, 0x272d49), 0.),
                        linear_color_stop(palette.tone(0xeaf4fd, 0x22364e), 1.),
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
                            ),
                    )
                    .when(!in_library, |hero| {
                        hero.child(self.install_action(product, &choice, installed, cx))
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
                    .bg(palette.tone(0xf5efe2, 0x292626))
                    .border_1()
                    .border_color(palette.tone(0xece3d0, 0x473d38))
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

    fn install_action(
        &self,
        product: &Product,
        choice: &Key,
        installed: bool,
        cx: &Context<Self>,
    ) -> AnyElement {
        let key = choice.clone();
        let install = primary("install", if installed { "Installed" } else { "Install" })
            .disabled(installed || self.loading || self.working)
            .on_click(cx.listener(move |view, _, _, cx| {
                view.package_action(key.clone(), Operation::Install, cx)
            }));
        if product.offers.len() == 1 {
            return install.into_any_element();
        }
        let weak = cx.weak_entity();
        let id = product.identity.clone();
        let chosen = choice.clone();
        let sources = product
            .offers
            .iter()
            .map(|offer| offer.key.clone())
            .collect::<Vec<_>>();
        DropdownButton::new("install-source")
            .primary()
            .rounded(px(999.))
            .button(install)
            .dropdown_menu(move |mut menu, _, _| {
                for key in &sources {
                    let (weak, id, key) = (weak.clone(), id.clone(), key.clone());
                    let selected = key == chosen;
                    menu = menu.item(PopupMenuItem::new(key.label()).checked(selected).on_click(
                        move |_, _, cx| {
                            let _ = weak.update(cx, |view, cx| {
                                view.selected.insert(id.clone(), key.clone());
                                cx.notify();
                            });
                        },
                    ));
                }
                menu
            })
            .into_any_element()
    }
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
                palette.tone(0xe7f5ed, 0x214338)
            } else {
                palette.soft_blue()
            })
            .text_color(if installed {
                palette.tone(0x126849, 0x9be3c4)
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
    surface(palette)
        .h(px(150.))
        .flex()
        .flex_col()
        .gap_3()
        .items_center()
        .justify_center()
        .text_color(palette.muted())
        .child(Icon::new(icon).size(px(23.)))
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
        .text_color(palette.tone(0x1b2b4c, 0xdce8ff))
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
                            palette.soft_blue()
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
                .border_color(palette.tone(0xcfdcf1, 0x405477))
                .shadow_md()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap_2()
                        .border_b_1()
                        .border_color(palette.border())
                        .bg(palette.tone(0xf6f8fe, 0x242e3c))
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

const DESKTOP_APPS: [(&str, &str, &str); 5] = [
    ("org.gimp.GIMP", "GIMP", "branding/gimp.png"),
    ("org.mozilla.firefox", "Firefox", "branding/firefox.png"),
    ("org.videolan.VLC", "VLC", "branding/vlc.png"),
    ("org.blender.Blender", "Blender", "branding/blender.png"),
    ("org.inkscape.Inkscape", "Inkscape", "branding/inkscape.png"),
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
        "branding/logo.png" => include_bytes!("../logo.png"),
        "branding/neovim.png" => include_bytes!("../assets/neovim.png"),
        "branding/gimp.png" => include_bytes!("../assets/gimp.png"),
        "branding/gimp-preview-1.png" => include_bytes!("../assets/gimp-preview-1.png"),
        "branding/gimp-preview-2.png" => include_bytes!("../assets/gimp-preview-2.png"),
        "branding/vlc.png" => include_bytes!("../assets/vlc.png"),
        "branding/firefox.png" => include_bytes!("../assets/firefox.png"),
        "branding/blender.png" => include_bytes!("../assets/blender.png"),
        "branding/inkscape.png" => include_bytes!("../assets/inkscape.png"),
        _ => return None,
    })
}

fn component_id(product: &Product) -> &str {
    match &product.identity {
        Identity::Component(id) => id,
        Identity::Source(_) => "",
    }
}

fn desktop_app(product: &Product) -> Option<&'static (&'static str, &'static str, &'static str)> {
    DESKTOP_APPS
        .iter()
        .find(|(id, _, _)| *id == component_id(product))
}

fn is_featured(product: &Product) -> bool {
    desktop_app(product).is_some()
        || matches!(component_id(product), "io.neovim.nvim" | "org.jqlang.jq")
}

fn discovery_priority(product: &Product) -> u8 {
    if let Some(index) = DESKTOP_APPS
        .iter()
        .position(|(id, _, _)| *id == component_id(product))
    {
        index as u8
    } else if matches!(component_id(product), "io.neovim.nvim" | "org.jqlang.jq") {
        5
    } else if catalog_kind(product) != Kind::Package {
        6
    } else {
        7
    }
}

fn catalog_kind(product: &Product) -> Kind {
    if desktop_app(product).is_some() {
        Kind::Desktop
    } else if matches!(component_id(product), "io.neovim.nvim" | "org.jqlang.jq")
        || product.preferred().key.native_name() == "git"
    {
        Kind::CommandLine
    } else {
        display_offer(product).kind
    }
}

fn product_name(product: &Product) -> &str {
    if let Some((_, name, _)) = desktop_app(product) {
        name
    } else if component_id(product) == "io.neovim.nvim" {
        "Neovim"
    } else {
        &display_offer(product).name
    }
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
    let kind = catalog_kind(product);
    if let Some(path) = product
        .offers
        .iter()
        .filter_map(|offer| offer.icon.as_ref())
        .find(|path| path.is_file())
    {
        return image_tile(palette, path.clone(), kind, edge);
    }
    if component_id(product) == "io.neovim.nvim" {
        return image_tile(palette, "branding/neovim.png", kind, edge);
    }
    if let Some((_, _, source)) = desktop_app(product) {
        return image_tile(palette, *source, kind, edge);
    }
    kind_tile(palette, kind, edge)
}

fn offer_icon(palette: Palette, offer: &Offer, edge: f32) -> Div {
    match offer.icon.as_ref().filter(|path| path.is_file()) {
        Some(path) => image_tile(palette, path.clone(), offer.kind, edge),
        None => kind_tile(palette, offer.kind, edge),
    }
}

fn image_tile(
    palette: Palette,
    source: impl Into<gpui::ImageSource>,
    kind: Kind,
    edge: f32,
) -> Div {
    let image_size = edge * 0.83;
    tile(edge, palette.surface()).child(
        img(source)
            .size(px(image_size))
            .object_fit(ObjectFit::Contain)
            .with_loading(move || kind_tile(palette, kind, image_size).into_any_element())
            .with_fallback(move || kind_tile(palette, kind, image_size).into_any_element()),
    )
}

fn kind_tile(palette: Palette, kind: Kind, edge: f32) -> Div {
    let (icon, tint, ink) = match kind {
        Kind::Desktop => (
            IconName::LayoutDashboard,
            palette.tone(0xe7edff, 0x303c62),
            palette.tone(0x4057a2, 0xb5c8ff),
        ),
        Kind::CommandLine => (
            IconName::SquareTerminal,
            palette.tone(0xdff3ec, 0x244438),
            palette.tone(0x286a5b, 0x9de1c4),
        ),
        Kind::Library => (
            IconName::BookOpen,
            palette.tone(0xeee7ff, 0x3d2f57),
            palette.tone(0x69519c, 0xd8bcff),
        ),
        Kind::Driver => (
            IconName::Settings2,
            palette.tone(0xffecdc, 0x533928),
            palette.tone(0x915020, 0xffc795),
        ),
        Kind::Runtime | Kind::Sdk => (
            IconName::Frame,
            palette.tone(0xffe6ed, 0x4c3042),
            palette.tone(0x8f4560, 0xfab5cf),
        ),
        Kind::Package => (IconName::Inbox, palette.soft_blue(), palette.accent()),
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
