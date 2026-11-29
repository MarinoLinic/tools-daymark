use crate::ui::{Page, Palette, heading_font};
use eframe::egui::{self, Align2, Color32, FontId, Id, Pos2, Rect, Stroke, Vec2};
use std::time::Duration;

const PREVIEW_DWELL: f64 = 0.24;
const PREVIEW_WARM: f64 = 0.20;
const PREVIEW_ENTER: f64 = 0.16;

pub fn allows_motion() -> bool {
    #[cfg(windows)]
    {
        use windows_sys::Win32::UI::WindowsAndMessaging::{
            SPI_GETCLIENTAREAANIMATION, SystemParametersInfoW,
        };
        let mut enabled = 0i32;
        // Windows writes a BOOL into the caller's buffer.
        unsafe {
            SystemParametersInfoW(
                SPI_GETCLIENTAREAANIMATION,
                0,
                (&mut enabled as *mut i32).cast(),
                0,
            ) != 0
                && enabled != 0
        }
    }
    #[cfg(not(windows))]
    {
        true
    }
}

#[derive(Default)]
pub struct Preview {
    anchor: Option<Id>,
    deadline: f64,
    opened_at: Option<f64>,
    last_visible: Option<f64>,
    dismissed: bool,
}

impl Preview {
    fn update(
        &mut self,
        now: f64,
        target: Option<Id>,
        keyboard: bool,
        dismiss: bool,
    ) -> Option<f64> {
        if target != self.anchor {
            self.anchor = target;
            self.opened_at = None;
            self.dismissed = false;
            let warm = self
                .last_visible
                .is_some_and(|last| now - last <= PREVIEW_WARM);
            self.deadline = if warm || keyboard {
                now
            } else {
                now + PREVIEW_DWELL
            };
        }
        target?;
        if dismiss {
            self.dismissed = true;
        }
        if self.dismissed || (!keyboard && now < self.deadline) {
            return None;
        }
        self.last_visible = Some(now);
        Some(*self.opened_at.get_or_insert(now))
    }

    pub fn show(
        &mut self,
        ctx: &egui::Context,
        p: Palette,
        motion: bool,
        target: Option<Card>,
    ) -> Option<Rect> {
        let (now, escape, screen) = ctx.input(|input| {
            (
                input.time,
                input.key_pressed(egui::Key::Escape),
                input.content_rect(),
            )
        });
        let opened = self.update(
            now,
            target.as_ref().map(|target| target.id),
            target.as_ref().is_some_and(|target| !target.hovered),
            escape,
        );
        let target = target?;
        if screen.width() < 56. || screen.height() < 120. {
            return None;
        }
        let Some(opened) = opened else {
            if !self.dismissed {
                ctx.request_repaint_after(Duration::from_secs_f64((self.deadline - now).max(0.)));
            }
            return None;
        };
        let progress = if motion {
            ((now - opened) / PREVIEW_ENTER).clamp(0., 1.) as f32
        } else {
            1.
        };
        if progress < 1. {
            ctx.request_repaint();
        }

        let size = Vec2::new(screen.width().min(250.) - 16., 98.);
        let gap = 8.;
        let on_right = target.rect.right() + size.x + gap <= screen.right() - gap;
        let resting_x = if on_right {
            target.rect.right() + gap
        } else {
            target.rect.left() - gap - size.x
        };
        let offset = 4. * (1. - progress).powi(3) * if on_right { -1. } else { 1. };
        let rect = Rect::from_min_size(
            Pos2::new(
                (resting_x + offset).clamp(screen.left() + gap, screen.right() - size.x - gap),
                target.rect.top().clamp(
                    screen.top() + gap,
                    (screen.bottom() - size.y - gap).max(screen.top() + gap),
                ),
            ),
            size,
        );
        let mut painter = ctx.layer_painter(egui::LayerId::new(
            egui::Order::Tooltip,
            Id::unique("overview-preview"),
        ));
        painter.set_opacity(0.72 + 0.28 * progress);
        let shadow = egui::epaint::Shadow {
            offset: [0, 5],
            blur: 18,
            spread: 0,
            color: Color32::from_black_alpha(59),
        }
        .as_shape(rect, 10.);
        painter.add(shadow);
        painter.rect(
            rect,
            10.,
            p.surface,
            Stroke::new(1., p.line),
            egui::StrokeKind::Inside,
        );

        let left = rect.left() + 14.;
        let top = rect.top();
        painter.circle_filled(Pos2::new(left + 3., top + 17.), 3., target.tint);
        painter.text(
            Pos2::new(left + 13., top + 17.),
            Align2::LEFT_CENTER,
            target.context,
            FontId::proportional(11.),
            p.muted,
        );
        let mut text = egui::text::LayoutJob::simple(
            target.title,
            heading_font(16.),
            p.ink,
            rect.width() - 28.,
        );
        text.wrap.max_rows = 1;
        painter.galley(Pos2::new(left, top + 30.), painter.layout_job(text), p.ink);
        painter.line_segment(
            [
                Pos2::new(left, top + 58.),
                Pos2::new(rect.right() - 14., top + 58.),
            ],
            Stroke::new(1., p.line),
        );
        painter.text(
            Pos2::new(left, top + 77.),
            Align2::LEFT_CENTER,
            target.duration,
            heading_font(14.),
            p.ink,
        );
        painter.text(
            Pos2::new(rect.right() - 14., top + 77.),
            Align2::RIGHT_CENTER,
            target.share,
            FontId::proportional(11.),
            p.muted,
        );
        Some(rect)
    }
}

pub struct Card {
    pub id: Id,
    pub rect: Rect,
    pub hovered: bool,
    pub title: String,
    pub context: String,
    pub duration: String,
    pub share: String,
    pub tint: Color32,
}

/// Native-scale line icons, drawn at the center of the navigation row.
pub fn nav_icon(painter: &egui::Painter, at: Pos2, page: Page, color: Color32) {
    let stroke = Stroke::new(1.35, color);
    let line = |points: &[(f32, f32)]| {
        painter.add(egui::Shape::line(
            points.iter().map(|(x, y)| at + Vec2::new(*x, *y)).collect(),
            stroke,
        ));
    };
    let outline = |x, y, width, height, radius| {
        painter.rect_stroke(
            Rect::from_min_size(at + Vec2::new(x, y), Vec2::new(width, height)),
            radius,
            stroke,
            egui::StrokeKind::Middle,
        );
    };
    match page {
        Page::Overview => {
            outline(-6., -6., 5., 5., 1.);
            outline(1., -6., 5., 5., 1.);
            outline(-6., 1., 5., 5., 1.);
            outline(1., 1., 5., 5., 1.);
        }
        Page::Activity => line(&[
            (-7., 1.),
            (-3., 1.),
            (-1., -5.),
            (2., 5.),
            (4., 0.),
            (7., 0.),
        ]),
        Page::Usage => {
            for (y, end) in [(-4., 5.), (0., 1.), (4., 3.)] {
                line(&[(-6., y), (end, y)]);
            }
        }
        Page::Charts => {
            line(&[(-6., -5.), (-6., 5.), (6., 5.)]);
            for (x, y) in [(-3., 1.), (0., -2.), (4., -5.)] {
                line(&[(x, 3.), (x, y)]);
            }
        }
        Page::Categories => {
            line(&[
                (-6., -2.),
                (-2., -6.),
                (5., -6.),
                (6., -5.),
                (6., 1.),
                (0., 7.),
                (-6., 1.),
                (-6., -2.),
            ]);
            painter.circle_filled(at + Vec2::new(2.7, -3.), 1., color);
        }
        Page::Renames => {
            line(&[(-7., -5.), (1., -5.), (1., -2.)]);
            line(&[(-3., -5.), (-3., 6.)]);
            line(&[(-6., 6.), (0., 6.)]);
            line(&[(1., 2.), (7., 2.), (7., 6.)]);
            line(&[(3., 2.), (3., 6.), (7., 6.)]);
        }
        Page::Archives => {
            outline(-6., -5., 12., 3.5, 1.);
            line(&[(-5., -1.), (-5., 6.), (5., 6.), (5., -1.)]);
            line(&[(-2., 1.), (2., 1.)]);
        }
        Page::Data => {
            line(&[
                (-7., -5.),
                (-4., -8.),
                (4., -8.),
                (7., -5.),
                (4., -2.),
                (-4., -2.),
                (-7., -5.),
                (-7., 5.),
                (-4., 8.),
                (4., 8.),
                (7., 5.),
                (7., -5.),
            ]);
            line(&[(-7., 0.), (-4., 3.), (4., 3.), (7., 0.)]);
        }
        Page::Settings => {
            for (x, y) in [(-4., -2.), (0., 2.), (4., -1.)] {
                line(&[(x, -6.), (x, 6.)]);
                painter.circle_filled(at + Vec2::new(x, y), 1.9, color);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preview_flips_and_settles_without_motion_when_requested() {
        let ctx = egui::Context::default();
        crate::ui::install_fonts(&ctx);
        let p = Palette::new(false);
        let bounds = Rect::from_min_size(Pos2::ZERO, Vec2::new(640., 480.));
        let anchor = Rect::from_min_size(Pos2::new(420., 450.), Vec2::new(180., 22.));
        let mut animated = Preview::default();
        let mut reduced = Preview::default();
        let mut positions = None;
        let mut output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(bounds),
                time: Some(1.),
                ..Default::default()
            },
            |ui| {
                let card = || Card {
                    id: Id::unique("workspace-motion-test"),
                    rect: anchor,
                    hovered: false,
                    title: "Example app".into(),
                    context: "Development".into(),
                    duration: "42m 00s".into(),
                    share: "15% of range".into(),
                    tint: p.accent,
                };
                positions = Some((
                    animated.show(ui.ctx(), p, true, Some(card())).unwrap(),
                    reduced.show(ui.ctx(), p, false, Some(card())).unwrap(),
                ));
            },
        );
        output.textures_delta.clear();
        let (animated_at_start, reduced_at_start) = positions.unwrap();
        assert!(bounds.contains_rect(reduced_at_start));
        assert!(reduced_at_start.right() < anchor.left());
        assert_eq!(animated_at_start.left() - reduced_at_start.left(), 4.);
        assert_eq!(animated_at_start.top(), reduced_at_start.top());
    }

    #[test]
    fn preview_cancels_sweeps_switches_warm_and_obeys_escape() {
        let mut preview = Preview::default();
        let a = Id::unique("workspace-preview-test-a");
        let b = Id::unique("workspace-preview-test-b");
        assert!(preview.update(0., Some(a), false, false).is_none());
        assert!(preview.update(0.10, Some(b), false, false).is_none());
        assert!(preview.update(0.25, Some(b), false, false).is_none());
        assert_eq!(preview.update(0.35, Some(b), false, false), Some(0.35));
        assert_eq!(preview.update(0.37, Some(a), false, false), Some(0.37));
        assert!(preview.update(0.40, Some(a), false, true).is_none());
        assert!(preview.update(0.60, Some(a), false, false).is_none());
        assert!(preview.update(0.61, None, false, false).is_none());
        assert_eq!(preview.update(1.00, Some(a), true, false), Some(1.00));
    }
}
