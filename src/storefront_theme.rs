use gpui::{App, Rgba, Window, px, rgb};
use gpui_component::Theme;

#[derive(Clone, Copy)]
pub(super) struct Palette {
    dark: bool,
}

impl Palette {
    pub fn current(cx: &App) -> Self {
        Self {
            dark: Theme::global(cx).is_dark(),
        }
    }

    pub fn tone(self, light: u32, dark: u32) -> Rgba {
        rgb(if self.dark { dark } else { light })
    }

    pub fn background(self) -> Rgba {
        self.tone(0xf6f7fb, 0x212121)
    }
    pub fn chrome(self) -> Rgba {
        self.tone(0xffffff, 0x181818)
    }
    pub fn surface(self) -> Rgba {
        self.tone(0xffffff, 0x282828)
    }
    pub fn border(self) -> Rgba {
        self.tone(0xe1e5ee, 0x414141)
    }
    pub fn text(self) -> Rgba {
        self.tone(0x192336, 0xededed)
    }
    pub fn muted(self) -> Rgba {
        self.tone(0x58657a, 0xafafaf)
    }
    pub fn accent(self) -> Rgba {
        self.tone(0x1d5ebd, 0xededed)
    }
    pub fn focus_ring(self) -> Rgba {
        self.tone(0x1d5ebd, 0x9f9f9f)
    }
    pub fn warning(self) -> Rgba {
        self.tone(0x9d471c, 0xdec29f)
    }
    pub fn accent_surface(self) -> Rgba {
        self.tone(0xe8effd, 0x414141)
    }
    pub fn selected(self) -> Rgba {
        self.tone(0xe9edf6, 0x414141)
    }
}

pub(super) fn apply(window: &mut Window, cx: &mut App) {
    Theme::sync_system_appearance(Some(window), cx);
    let palette = Palette::current(cx);
    let theme = Theme::global_mut(cx);
    theme.colors.background = palette.surface().into();
    theme.colors.foreground = palette.text().into();
    theme.colors.muted_foreground = palette.muted().into();
    theme.colors.border = palette.border().into();
    theme.colors.input = palette.border().into();
    theme.colors.ring = palette.focus_ring().into();
    theme.colors.primary = palette.tone(0x1d5ebd, 0xf3f3f3).into();
    theme.colors.primary_foreground = palette.tone(0xffffff, 0x0d0d0d).into();
    if theme.is_dark() {
        let colors = &mut theme.colors;
        colors.title_bar = palette.chrome().into();
        colors.title_bar_border = palette.border().into();
        colors.primary_hover = rgb(0xdcdcdc).into();
        colors.primary_active = rgb(0xb9b9b9).into();
        colors.accent = rgb(0x303030).into();
        colors.accent_foreground = palette.text().into();
        colors.secondary = rgb(0x303030).into();
        colors.secondary_hover = palette.selected().into();
        colors.secondary_active = palette.selected().into();
        colors.secondary_foreground = palette.text().into();
        colors.popover = rgb(0x303030).into();
        colors.popover_foreground = palette.text().into();
        colors.list_hover = palette.selected().into();
        colors.list_active = palette.selected().into();
        colors.list_active_border = palette.focus_ring().into();
        colors.selection = rgb(0x5d5d5d).into();
    }
    theme.radius = px(9.);
}
