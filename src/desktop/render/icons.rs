use eframe::egui::{self, Color32, Rect, Stroke, StrokeKind, Ui};

#[derive(Clone, Copy)]
pub(in crate::desktop) enum WorkbenchIcon {
    Sidebar,
    More,
    Review,
    File,
    Folder,
    Terminal,
    Plus,
    Chevron,
    Branch,
    Copy,
    Search,
    Sliders,
    Attach,
    Send,
}

/// Paint inside the supplied icon slot. The surrounding native widget owns focus and input.
pub(in crate::desktop) fn glyph(ui: &Ui, rect: Rect, icon: WorkbenchIcon, color: Color32) {
    let scale = rect.width().min(rect.height()).min(20.0) / 20.0;
    let pos = |x: f32, y: f32| rect.center() + egui::vec2(x - 10.0, y - 10.0) * scale;
    let stroke = Stroke::new(1.6 * scale, color);
    let p = ui.painter();
    let line = |points: &[(f32, f32)]| {
        for pair in points.windows(2) {
            p.line_segment(
                [pos(pair[0].0, pair[0].1), pos(pair[1].0, pair[1].1)],
                stroke,
            );
        }
    };
    let outline = |x, y, right, bottom, radius| {
        p.rect_stroke(
            Rect::from_min_max(pos(x, y), pos(right, bottom)),
            radius,
            stroke,
            StrokeKind::Inside,
        );
    };
    match icon {
        WorkbenchIcon::Sidebar => {
            outline(2., 3., 18., 17., 2);
            line(&[(7.5, 4.), (7.5, 16.)]);
        }
        WorkbenchIcon::More => {
            for x in [4., 10., 16.] {
                p.circle_filled(pos(x, 10.), 1.35 * scale, color);
            }
        }
        WorkbenchIcon::Review => {
            line(&[(2., 6.), (9., 6.)]);
            line(&[(5.5, 2.5), (5.5, 9.5)]);
            line(&[(11., 14.), (18., 14.)]);
        }
        WorkbenchIcon::File => {
            line(&[
                (4., 2.),
                (11., 2.),
                (16., 7.),
                (16., 18.),
                (4., 18.),
                (4., 2.),
            ]);
            line(&[(11., 2.), (11., 7.), (16., 7.)]);
        }
        WorkbenchIcon::Folder => line(&[
            (2., 5.),
            (8., 5.),
            (10., 7.),
            (18., 7.),
            (18., 16.),
            (2., 16.),
            (2., 5.),
        ]),
        WorkbenchIcon::Terminal => {
            line(&[(3., 5.), (8., 10.), (3., 15.)]);
            line(&[(10., 15.), (17., 15.)]);
        }
        WorkbenchIcon::Plus => {
            line(&[(10., 3.), (10., 17.)]);
            line(&[(3., 10.), (17., 10.)]);
        }
        WorkbenchIcon::Chevron => line(&[(5., 8.), (10., 13.), (15., 8.)]),
        WorkbenchIcon::Branch => {
            for (x, y) in [(5., 4.), (5., 16.), (15., 5.)] {
                p.circle_stroke(pos(x, y), 2.1 * scale, stroke);
            }
            line(&[(5., 6.), (5., 14.)]);
            line(&[(15., 7.), (15., 9.), (12., 12.), (5., 12.)]);
        }
        WorkbenchIcon::Copy => {
            outline(7., 7., 17., 18., 2);
            line(&[(4., 13.), (3., 13.), (3., 3.), (13., 3.), (13., 4.)]);
        }
        WorkbenchIcon::Search => {
            p.circle_stroke(pos(8.5, 8.5), 5.5 * scale, stroke);
            line(&[(13., 13.), (18., 18.)]);
        }
        WorkbenchIcon::Sliders => {
            line(&[(2., 6.), (7., 6.)]);
            line(&[(11., 6.), (18., 6.)]);
            line(&[(2., 14.), (11., 14.)]);
            line(&[(15., 14.), (18., 14.)]);
            p.circle_stroke(pos(9., 6.), 2. * scale, stroke);
            p.circle_stroke(pos(13., 14.), 2. * scale, stroke);
        }
        WorkbenchIcon::Attach => line(&[
            (6., 11.),
            (12., 5.),
            (14., 5.),
            (15., 6.),
            (15., 8.),
            (8., 15.),
            (5., 15.),
            (3., 13.),
            (3., 10.),
            (11., 2.),
            (15., 2.),
            (18., 5.),
            (18., 9.),
            (10., 17.),
            (7., 18.),
        ]),
        WorkbenchIcon::Send => {
            line(&[(10., 17.), (10., 3.)]);
            line(&[(4., 9.), (10., 3.), (16., 9.)]);
        }
    }
}
