use eframe::egui::*;

// Radix Olive neutrals and Lime highlights. Use the dark shades for text
// and controls, and the brighter shades for fills on light surfaces.
pub(super) const PAGE: Color32 = Color32::from_rgb(0xf8, 0xfa, 0xf8);
pub(super) const PANEL: Color32 = Color32::WHITE;
pub(super) const INK: Color32 = Color32::from_rgb(0x1d, 0x21, 0x1c);
pub(super) const MUTED: Color32 = Color32::from_rgb(0x60, 0x65, 0x5f);
pub(super) const LINE: Color32 = Color32::from_rgb(0xd7, 0xda, 0xd7);
const BORDER: Color32 = Color32::from_rgb(0xb9, 0xbc, 0xb8);
const HOVER: Color32 = Color32::from_rgb(0xee, 0xf6, 0xd6);
const SELECTION: Color32 = Color32::from_rgb(0xd3, 0xe7, 0xa6);
pub(super) const BACKDROP: Color32 = Color32::from_rgba_premultiplied(7, 8, 7, 65);

pub(super) const LIME: Color32 = Color32::from_rgb(0xbd, 0xee, 0x63);
pub(super) const ACTION: Color32 = INK;
pub(super) const ACTION_HOVER: Color32 = Color32::from_rgb(0x37, 0x40, 0x1c);
pub(super) const ACTION_PRESSED: Color32 = Color32::from_rgb(0x14, 0x18, 0x10);
pub(super) const FOCUS: Color32 = Color32::from_rgb(0x50, 0x73, 0x25);
pub(super) const ACCENT: Color32 = Color32::from_rgb(0x3d, 0x57, 0x1c);
pub(super) const SUCCESS: Color32 = FOCUS;
pub(super) const RED: Color32 = Color32::from_rgb(0xb4, 0x23, 0x3c);
pub(super) const TRACK: Color32 = Color32::from_rgb(0x7f, 0x84, 0x7d);
pub(super) const PROGRESS: Color32 = LIME;
pub(super) const HIGHLIGHT: Color32 = Color32::from_rgb(0xd9, 0xf9, 0x9d);
pub(super) const EDGE: Color32 = Color32::from_rgb(0x68, 0x94, 0x27);
pub(super) const CONNECTION: Color32 = Color32::from_rgb(0x97, 0xb5, 0x68);
pub(super) const DISPLAY_BORDER: Color32 = Color32::from_rgb(0x89, 0x8e, 0x87);

pub(super) fn apply(ctx: &Context) {
    ctx.set_theme(Theme::Light);
    ctx.style_mut(|s| {
        let v = &mut s.visuals;
        v.panel_fill = PAGE;
        v.window_fill = PANEL;
        v.window_stroke = Stroke::new(1.0f32, BORDER);
        v.window_corner_radius = 6.into();
        v.menu_corner_radius = 5.into();
        v.extreme_bg_color = PANEL;
        v.faint_bg_color = HOVER;
        v.code_bg_color = HIGHLIGHT;
        v.error_fg_color = RED;
        v.warn_fg_color = Color32::from_rgb(0x94, 0x4b, 0x05);
        v.popup_shadow = Shadow {
            offset: [0, 5],
            blur: 22,
            spread: 0,
            color: Color32::from_rgba_unmultiplied(29, 33, 28, 32),
        };
        v.window_shadow.color = v.popup_shadow.color;
        v.text_cursor.stroke.color = ACCENT;
        v.hyperlink_color = ACCENT;
        v.selection.bg_fill = SELECTION;
        v.selection.stroke = Stroke::new(1.0f32, INK);
        v.override_text_color = Some(INK);
        v.interact_cursor = Some(CursorIcon::PointingHand);
        let widgets = &mut v.widgets;
        widgets.noninteractive.bg_stroke = Stroke::new(1.0f32, LINE);
        widgets.noninteractive.fg_stroke.color = MUTED;
        for (style, fill, border) in [
            (&mut widgets.inactive, PANEL, BORDER),
            (&mut widgets.hovered, HOVER, ACCENT),
            (&mut widgets.active, SELECTION, FOCUS),
            (&mut widgets.open, HOVER, FOCUS),
        ] {
            style.bg_fill = fill;
            style.weak_bg_fill = fill;
            style.bg_stroke = Stroke::new(1.0f32, border);
            style.fg_stroke.color = INK;
            style.corner_radius = 4.into();
            style.expansion = 0.;
        }
        s.spacing.item_spacing = vec2(10., 9.);
        s.spacing.button_padding = vec2(11., 6.);
        s.spacing.interact_size.y = 30.;
        for t in [TextStyle::Body, TextStyle::Button] {
            s.text_styles.insert(t, FontId::proportional(15.));
        }
    });
}
