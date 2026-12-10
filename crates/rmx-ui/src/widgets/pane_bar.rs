//! The bar on top of each pane, the same for every kind of session: which session this is, whether
//! it is encrypted, what there is to know about it at a glance, tools for it, a handle for moving
//! the pane and, under the pointer, what can be done with it.

use std::time::Instant;

use egui::{Color32, CornerRadius, CursorIcon, Id, Rect, Sense, Ui, Vec2, pos2};

use crate::action::{PaneId, UiAction};
use crate::draw::{elided_at, hline, palette};
use crate::theme::{PANE_BAR_HEIGHT, RADIUS_SM, TEXT_SM, TEXT_XS};
use crate::{fonts, icons};

use super::controls::{paint_close_button, paint_icon_button};
use super::pane_facts::{Detail, FactTint, PaneFact, PaneSecurity, PaneTool};
use super::panels::Reveal;

/// How far the controls drop into place as they appear.
const DROP: f32 = 4.;
const BUTTON: f32 = PANE_BAR_HEIGHT - 4.;

/// The state of a pane's connection.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PaneStatus {
    Connected,
    Connecting,
    Disconnected,
    Failed,
}

/// What a pane's bar shows.
#[derive(Clone, Copy, Debug)]
pub struct PaneBarView<'a> {
    pub pane: PaneId,
    pub status: PaneStatus,
    pub title: &'a str,
    /// What there is to know besides the name, shown on hovering it.
    pub tooltip: &'a str,
    pub focused: bool,
    /// The tab has other panes, so this one can be zoomed.
    pub grouped: bool,
    pub zoomed: bool,
    /// Whether its files can be opened.
    pub files: bool,
    /// Whether it is in the broadcast group, for a pane that takes typing; `None` for one that
    /// cannot join.
    pub broadcast: Option<bool>,
    /// Whether, and how, the session is protected: a lock at the front, and nothing where that
    /// is not the question, as for a local shell.
    pub security: Option<&'a PaneSecurity>,
    /// What there is to know about the session at a glance, after the name.
    pub facts: &'a [PaneFact],
    /// Controls that open a menu, after the facts.
    pub tools: &'a [PaneTool],
}

/// What the badge of a pane in the broadcast group says.
const BROADCAST_BADGE: &str = "Broadcast";
/// What the badge of an unencrypted session says, and what hovering it explains.
const UNENCRYPTED_BADGE: &str = "Not encrypted";
const UNENCRYPTED_TIP: &str = "This session is not encrypted: anyone on the network between \
    here and the server can see and change it. Use a server with TLS (VeNCrypt), or reach it \
    through an SSH jump host.";

/// Between one fact or tool and the next, and between an icon and its text.
const ITEM_GAP: f32 = 12.;
const ICON_GAP: f32 = 4.;
/// Between the status dot and what follows it.
const TITLE_GAP: f32 = 10.;
/// The status dot's radius, and the room between the name and it.
const DOT: f32 = 3.;
const DOT_GAP: f32 = 7.;
/// What a detail card may be as wide as, before its values wrap.
const CARD_WIDTH: f32 = 360.;
/// The height of a tool, and the room around its label.
const TOOL_HEIGHT: f32 = 20.;
const TOOL_PAD: f32 = 6.;

/// Draw the bar of a pane in `rect`, which is [`PANE_BAR_HEIGHT`] tall.
pub fn pane_bar(
    ui: &mut Ui,
    rect: Rect,
    view: &PaneBarView<'_>,
    reveal: &mut Reveal,
    now: Instant,
) -> Option<UiAction> {
    let p = palette(ui);
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, 0., p.background);
    hline(&painter, rect.left(), rect.right(), rect.bottom() - 1., p.border);

    let y = rect.center().y - 0.5;

    let pane = view.pane;
    let id = Id::unique(("pane-bar", pane.0));
    let mut action = None;
    let grab = ui.interact(rect, id.with("grab"), Sense::click_and_drag());
    if grab.drag_started_by(egui::PointerButton::Primary) {
        action = Some(UiAction::PaneDragStart(pane));
    } else if grab.double_clicked() && view.grouped {
        action = Some(UiAction::PaneZoom(pane));
    } else if grab.clicked() {
        action = Some(UiAction::PaneFocus(pane));
    }
    if grab.secondary_clicked() {
        let pos = grab.interact_pointer_pos().unwrap_or(rect.center());
        action = Some(UiAction::PaneMenu { id: pane, pos });
    }

    let near = ui.rect_contains_pointer(rect);
    let shown = reveal.level(near, now);
    match reveal.wake(now) {
        Some(at) if at <= now => ui.ctx().request_repaint(),
        Some(at) => ui.ctx().request_repaint_after(at - now),
        None => (),
    }

    // The buttons, from the right; what is not shown takes no room and no clicks.
    let reconnect = matches!(view.status, PaneStatus::Disconnected | PaneStatus::Failed);
    let zoom_glyph = if view.zoomed { icons::COPY } else { icons::SQUARE };
    let mut buttons = vec![(icons::X, "Close", UiAction::PaneClose(pane))];
    if view.grouped {
        buttons.push((zoom_glyph, "Zoom", UiAction::PaneZoom(pane)));
    }
    buttons.push((icons::ROWS_2, "Split down", UiAction::PaneSplitDown(pane)));
    buttons.push((icons::COLUMNS_2, "Split right", UiAction::PaneSplitRight(pane)));
    if let Some(joined) = view.broadcast {
        let tip = if joined { "Stop broadcasting" } else { "Broadcast input" };
        buttons.push((icons::CABLE, tip, UiAction::PaneBroadcast(pane)));
    }
    if view.files {
        buttons.push((icons::FOLDER_SYNC, "Files", UiAction::PaneOpenFiles(pane)));
    }
    if reconnect {
        buttons.push((icons::PLUG, "Reconnect", UiAction::PaneReconnect(pane)));
    }
    let room = buttons.len() as f32 * (BUTTON + 2.) + 4.;

    // Over a button or a tool the pointer clicks; anywhere else on the bar it takes hold of the pane.
    let mut on_control = false;
    let mut x = rect.right() - 2.;
    if shown > 0. {
        let builder = egui::UiBuilder::new().id_salt(id.with("controls")).max_rect(rect);
        let mut child = ui.new_child(builder);
        child.set_opacity(shown);
        let dy = ((shown - 1.) * DROP).round();
        for (glyph, tip, button_action) in buttons {
            x -= BUTTON;
            let cell = Rect::from_min_size(pos2(x, rect.top() + 2. + dy), Vec2::splat(BUTTON));
            x -= 2.;
            let response = child.interact(cell, id.with(tip), Sense::click()).on_hover_text(tip);
            if glyph == icons::X {
                paint_close_button(&child, cell, 12., &response);
            } else {
                paint_icon_button(&child, cell, glyph, 12., &response);
            }
            on_control |= response.hovered();
            if response.clicked() {
                action = Some(button_action);
            }
        }
    }

    // The name and where it goes give way smoothly as the buttons come.
    let end = rect.right() - 8. - room * shown;
    let full = rect.right() - 8.;
    let centered = |height: f32| (y - height / 2.).round();
    // What hovering explains, as a card: the lock, the dot and each fact.
    let mut details: Vec<(Rect, &Detail)> = Vec::new();
    let mut start = rect.left() + 10.;

    // First of all, whether the session is protected.
    if let Some(security) = view.security {
        let (glyph, color) = match (security.encrypted, security.trusted) {
            (true, true) => (icons::LOCK, p.success),
            (true, false) => (icons::LOCK, p.warning),
            (false, _) => (icons::LOCK_OPEN, p.danger),
        };
        let lock = painter.layout_no_wrap(glyph.to_string(), fonts::icon(TEXT_XS + 1.), color);
        let width = lock.size().x;
        painter.galley_with_override_text_color(pos2(start, centered(lock.size().y)), lock, color);
        let zone = Rect::from_x_y_ranges(start - 4.0..=start + width + 4., rect.y_range());
        details.push((zone, &security.detail));
        start += width + 8.;
    }
    // Badges say what must not go unnoticed before the name, whether the pointer is there or not.
    let mut badge = |text: &str, color: Color32| {
        let galley = painter.layout_no_wrap(text.to_owned(), fonts::medium(TEXT_XS), color);
        let size = galley.size() + Vec2::new(12., 2.);
        let badge = Rect::from_min_size(pos2(start, y - size.y / 2.), size);
        painter.rect_filled(badge, CornerRadius::same(RADIUS_SM), color.gamma_multiply(0.18));
        painter.galley(badge.min + Vec2::new(6., 1.), galley, color);
        start = badge.right() + 8.;
        badge
    };
    let unencrypted = view
        .security
        .filter(|security| !security.encrypted)
        .map(|_| badge(UNENCRYPTED_BADGE, p.danger));
    if view.broadcast == Some(true) {
        badge(BROADCAST_BADGE, p.warning);
    }
    let (font, color) = if view.focused {
        (fonts::medium(TEXT_SM), p.foreground)
    } else {
        (fonts::regular(TEXT_SM), p.muted_fg)
    };
    let dot_room = DOT_GAP + 2. * DOT;
    let room_for_name = (end - start - dot_room).max(0.);
    let title = elided_at(&painter, start, y, view.title, font, color, room_for_name);

    // Then how the connection is doing, right after its name.
    let (dot_color, status) = match view.status {
        PaneStatus::Connected => (p.success, &CONNECTED),
        PaneStatus::Connecting => (p.warning, &CONNECTING),
        PaneStatus::Disconnected => (p.muted_fg, &DISCONNECTED),
        PaneStatus::Failed => (p.danger, &FAILED),
    };
    let dot = start + title + DOT_GAP + DOT;
    painter.circle_filled(pos2(dot, y), DOT, dot_color);
    details.push((Rect::from_x_y_ranges(dot - 6.0..=dot + 6., rect.y_range()), status));

    // What follows goes in whatever room is left, in order: the facts, then the tools. What does
    // not fit before the buttons would be is left out whole, and what they come over fades as they
    // come, taking no clicks.
    let mut x = dot + DOT + TITLE_GAP;
    let fits = |x: f32, width: f32| x + width <= full;
    let fade = |x: f32, width: f32| if x + width > end { 1. - shown } else { 1. };

    for fact in view.facts {
        let text_color = if fact.tint == FactTint::High { p.warning } else { p.muted_fg };
        let icon_color = match fact.tint {
            FactTint::Plain | FactTint::High => p.muted_fg,
            FactTint::Down => p.success,
            FactTint::Up => p.info,
        };
        let icon = painter.layout_no_wrap(fact.glyph.to_string(), fonts::icon(TEXT_XS), icon_color);
        let text = painter.layout_no_wrap(fact.text.clone(), fonts::regular(TEXT_XS), text_color);
        let width = icon.size().x + ICON_GAP + text.size().x;
        if !fits(x, width) {
            break;
        }
        let alpha = fade(x, width);
        let text_x = x + icon.size().x + ICON_GAP;
        let (icon_y, text_y) = (centered(icon.size().y), centered(text.size().y));
        painter.galley_with_override_text_color(
            pos2(x, icon_y),
            icon,
            icon_color.gamma_multiply(alpha),
        );
        painter.galley_with_override_text_color(
            pos2(text_x, text_y),
            text,
            text_color.gamma_multiply(alpha),
        );
        if alpha >= 1. {
            let zone = Rect::from_x_y_ranges(x - 4.0..=x + width + 4., rect.y_range());
            // Facts side by side that explain the same thing, as traffic in and out, are one
            // zone with one card, which stays up as the pointer moves between them.
            match details.last_mut() {
                Some((last, detail)) if *detail == &fact.detail => *last = last.union(zone),
                _ => details.push((zone, &fact.detail)),
            }
        }
        x += width + ITEM_GAP;
    }

    for tool in view.tools {
        let font = fonts::regular(TEXT_XS);
        let icon = painter.layout_no_wrap(tool.glyph.to_string(), fonts::icon(TEXT_XS), p.muted_fg);
        let text = painter.layout_no_wrap(tool.label.clone(), font, p.muted_fg);
        let chevron = painter.layout_no_wrap(
            icons::CHEVRON_DOWN.to_string(),
            fonts::icon(TEXT_XS - 2.),
            p.muted_fg,
        );
        let width = TOOL_PAD
            + icon.size().x
            + ICON_GAP
            + text.size().x
            + ICON_GAP
            + chevron.size().x
            + TOOL_PAD;
        if !fits(x, width) {
            break;
        }
        let alpha = fade(x, width);
        let cell =
            Rect::from_min_size(pos2(x, centered(TOOL_HEIGHT)), Vec2::new(width, TOOL_HEIGHT));
        let mut hovered = false;
        if alpha >= 1. {
            let response = ui
                .interact(cell, id.with(("tool", tool.menu)), Sense::click())
                .on_hover_text(tool.tip);
            hovered = response.hovered();
            on_control |= hovered;
            if response.clicked() {
                let pos = pos2(cell.left(), rect.bottom() + 2.);
                action = Some(UiAction::PaneToolMenu { id: pane, menu: tool.menu, pos });
            }
        }
        if hovered {
            painter.rect_filled(cell, CornerRadius::same(RADIUS_SM), p.hover);
        }
        let color = if hovered { p.foreground } else { p.muted_fg }.gamma_multiply(alpha);
        let mut at = cell.left() + TOOL_PAD;
        for galley in [icon, text, chevron] {
            let width = galley.size().x;
            painter.galley_with_override_text_color(
                pos2(at, centered(galley.size().y)),
                galley,
                color,
            );
            at += width + ICON_GAP;
        }
        x += width + ITEM_GAP;
    }

    // Over something that explains itself the pointer reads; over a control it clicks; anywhere
    // else on the bar it takes hold of the pane. Dragging from what explains itself still moves the
    // pane, as those zones only sense hovering.
    let pointer = ui.input(|i| i.pointer.hover_pos());
    let over = |rect: Rect| pointer.is_some_and(|pos| rect.contains(pos));
    let explained = details.iter().position(|(zone, _)| over(*zone));
    if on_control {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    } else if grab.hovered() && explained.is_none() && !unencrypted.is_some_and(over) {
        ui.ctx().set_cursor_icon(CursorIcon::Grab);
    }
    if let Some(index) = explained.filter(|_| !on_control) {
        let (zone, detail) = details[index];
        ui.interact(zone, id.with(("detail", index)), Sense::hover())
            .on_hover_ui(|ui| detail_card(ui, detail));
    } else if grab.hovered() {
        let name = Rect::from_min_max(
            pos2(start, rect.top()),
            pos2((start + title).min(end), rect.bottom()),
        );
        if unencrypted.is_some_and(over) {
            grab.on_hover_text(UNENCRYPTED_TIP);
        } else if over(name) && !view.tooltip.is_empty() {
            grab.on_hover_text(view.tooltip);
        }
    }
    action
}

/// What the status dot explains.
static CONNECTED: std::sync::LazyLock<Detail> =
    std::sync::LazyLock::new(|| Detail::new("Connected"));
static CONNECTING: std::sync::LazyLock<Detail> =
    std::sync::LazyLock::new(|| Detail::new("Connecting"));
static DISCONNECTED: std::sync::LazyLock<Detail> =
    std::sync::LazyLock::new(|| Detail::new("Disconnected"));
static FAILED: std::sync::LazyLock<Detail> =
    std::sync::LazyLock::new(|| Detail::new("Could not connect"));

/// A card of `detail`: its title, then a label and a value a row, the values wrapping if long.
fn detail_card(ui: &mut Ui, detail: &Detail) {
    let p = palette(ui);
    ui.set_max_width(CARD_WIDTH);
    ui.label(egui::RichText::new(&detail.title).font(fonts::medium(TEXT_SM)).color(p.foreground));
    if detail.rows.is_empty() {
        return;
    }
    ui.add_space(4.);
    egui::Grid::new("detail-card").num_columns(2).spacing([12., 4.]).show(ui, |ui| {
        for (label, value) in &detail.rows {
            ui.label(egui::RichText::new(label).font(fonts::regular(TEXT_XS)).color(p.muted_fg));
            ui.add(
                egui::Label::new(
                    egui::RichText::new(value).font(fonts::regular(TEXT_XS)).color(p.foreground),
                )
                .wrap(),
            );
            ui.end_row();
        }
    });
}
