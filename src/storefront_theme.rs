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
        self.tone(0xf6f7fb, 0x141820)
    }
    pub fn surface(self) -> Rgba {
        self.tone(0xffffff, 0x1e2430)
    }
    pub fn border(self) -> Rgba {
        self.tone(0xe1e5ee, 0x353f50)
    }
    pub fn text(self) -> Rgba {
        self.tone(0x192336, 0xebf1fa)
    }
    pub fn muted(self) -> Rgba {
        self.tone(0x58657a, 0xaebbd0)
    }
    pub fn accent(self) -> Rgba {
        self.tone(0x1d5ebd, 0x9ac5ff)
    }
    pub fn warning(self) -> Rgba {
        self.tone(0x9d471c, 0xffb680)
    }
    pub fn soft_blue(self) -> Rgba {
        self.tone(0xe8effd, 0x293e61)
    }
    pub fn selected(self) -> Rgba {
        self.tone(0xe9edf6, 0x293342)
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
    theme.colors.ring = palette.accent().into();
    theme.colors.primary = palette.tone(0x1d5ebd, 0x8bbdff).into();
    theme.colors.primary_foreground = palette.tone(0xffffff, 0x12223a).into();
    theme.radius = px(9.);
}
