//! Identity-preserving, viewport-sized columns with optional row transitions.
//! Unlike iced's splice-based keyed column, equal-length sliding windows and
//! reorders move the actual child trees. Unmounted state is dropped immediately.
//! Animation stays widget-local, without app messages or an idle timer.
use iced::{
    Element, Event, Length, Rectangle, Size, Vector,
    advanced::{
        Clipboard, Layout, Renderer as _, Shell, Widget, layout, overlay, renderer,
        widget::{Operation, Tree, tree},
    },
    mouse,
    time::{Duration, Instant},
    window,
};
use std::{collections::HashMap, hash::Hash};

const DURATION: Duration = Duration::from_millis(180);

pub fn keyed_column<'a, Key: Clone + Eq + Hash + 'static, Message: 'a>(
    rows: Vec<(Key, Element<'a, Message>)>,
) -> Element<'a, Message> {
    animated_column(
        rows.into_iter()
            .map(|(key, row)| (key, false, row))
            .collect(),
    )
}

/// Only rows marked `true` move. Headings and virtualization spacers snap.
pub fn animated_column<'a, Key: Clone + Eq + Hash + 'static, Message: 'a>(
    rows: Vec<(Key, bool, Element<'a, Message>)>,
) -> Element<'a, Message> {
    let keys = rows
        .iter()
        .map(|(key, animate, _)| (key.clone(), *animate))
        .collect();
    let children = rows.into_iter().map(|(_, _, row)| row).collect();
    Element::new(KeyedColumn { keys, children })
}

struct KeyedColumn<'a, Key, Message> {
    keys: Vec<(Key, bool)>,
    children: Vec<Element<'a, Message>>,
}

struct Motion {
    from: f32,
    to: f32,
    started: Instant,
}

impl Motion {
    fn y(&self, now: Instant) -> f32 {
        let t = ((now - self.started).as_secs_f32() / DURATION.as_secs_f32()).min(1.);
        self.to + (self.from - self.to) * (1. - t).powi(3)
    }

    fn active(&self, now: Instant) -> bool {
        self.from != self.to && now - self.started < DURATION
    }
}

struct State<Key> {
    now: Instant,
    rows: HashMap<Key, Motion>,
    keys: Vec<Key>,
    animating: bool,
}

impl<Key> Default for State<Key> {
    fn default() -> Self {
        Self {
            now: Instant::now(),
            rows: HashMap::new(),
            keys: Vec::new(),
            animating: false,
        }
    }
}

impl<Key: Clone + Eq + Hash> State<Key> {
    fn layout(&mut self, keys: &[(Key, bool)], node: layout::Node) -> layout::Node {
        if !keys.iter().any(|(_, animate)| *animate) {
            self.rows.clear();
            self.animating = false;
            return node;
        }
        // Keep only mounted rows: scrolling a large library must not accumulate
        // widget state, nor make a newly appearing row fly in from a stale position.
        let mut previous = std::mem::take(&mut self.rows);
        self.animating = false;
        let children = keys
            .iter()
            .zip(node.children())
            .map(|((key, animate), child)| {
                if !animate {
                    return child.clone();
                }
                let target = child.bounds().y;
                let mut motion = previous.remove(key).unwrap_or(Motion {
                    from: target,
                    to: target,
                    started: self.now,
                });
                if motion.to != target {
                    motion = Motion {
                        from: motion.y(self.now),
                        to: target,
                        started: self.now,
                    };
                }
                let y = motion.y(self.now);
                self.animating |= motion.active(self.now);
                self.rows.insert(key.clone(), motion);
                child.clone().translate(Vector::new(0., y - target))
            })
            .collect();
        // Natural extent stays at the final layout; only row positions move.
        // Drawing, hit testing, sensors and operations all share this layout.
        layout::Node::with_children(node.size(), children)
    }
}

impl<Key: Clone + Eq + Hash + 'static, Message> Widget<Message, iced::Theme, iced::Renderer>
    for KeyedColumn<'_, Key, Message>
{
    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<State<Key>>()
    }
    fn state(&self) -> tree::State {
        tree::State::new(State::<Key> {
            keys: self.keys.iter().map(|(key, _)| key.clone()).collect(),
            ..State::<Key>::default()
        })
    }
    fn children(&self) -> Vec<Tree> {
        self.children.iter().map(Tree::new).collect()
    }
    fn diff(&self, tree: &mut Tree) {
        let state = tree.state.downcast_mut::<State<Key>>();
        state.now = state.now.max(Instant::now());
        // Steady-state fast path: identical key order avoids HashMap allocation
        // and double key cloning on every frame.
        if state.keys.len() == self.keys.len()
            && state
                .keys
                .iter()
                .zip(&self.keys)
                .all(|(old, (new, _))| old == new)
        {
            for (child_tree, child) in tree.children.iter_mut().zip(&self.children) {
                child_tree.diff(child);
            }
            return;
        }
        let mut previous: HashMap<_, _> = state
            .keys
            .drain(..)
            .zip(std::mem::take(&mut tree.children))
            .collect();
        tree.children = self
            .keys
            .iter()
            .zip(&self.children)
            .map(|((key, _), child)| {
                let mut tree = previous.remove(key).unwrap_or_else(|| Tree::new(child));
                tree.diff(child);
                tree
            })
            .collect();
        state
            .keys
            .extend(self.keys.iter().map(|(key, _)| key.clone()));
    }
    fn size(&self) -> Size<Length> {
        Size::new(Length::Fill, Length::Shrink)
    }
    fn layout(
        &mut self,
        tree: &mut Tree,
        renderer: &iced::Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        let node = layout::flex::resolve(
            layout::flex::Axis::Vertical,
            renderer,
            limits,
            Length::Fill,
            Length::Shrink,
            iced::Padding::ZERO,
            0.,
            iced::Alignment::Start,
            &mut self.children,
            &mut tree.children,
        );
        tree.state
            .downcast_mut::<State<Key>>()
            .layout(&self.keys, node)
    }
    fn operate(
        &mut self,
        tree: &mut Tree,
        layout: Layout<'_>,
        renderer: &iced::Renderer,
        operation: &mut dyn Operation,
    ) {
        operation.container(None, layout.bounds());
        operation.traverse(&mut |operation| {
            for ((child, tree), layout) in self
                .children
                .iter_mut()
                .zip(&mut tree.children)
                .zip(layout.children())
            {
                child
                    .as_widget_mut()
                    .operate(tree, layout, renderer, operation);
            }
        });
    }
    fn update(
        &mut self,
        tree: &mut Tree,
        event: &Event,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        renderer: &iced::Renderer,
        clipboard: &mut dyn Clipboard,
        shell: &mut Shell<'_, Message>,
        viewport: &Rectangle,
    ) {
        let state = tree.state.downcast_mut::<State<Key>>();
        if let Event::Window(window::Event::RedrawRequested(now)) = event {
            if state.animating {
                // iced may repeat this event after relayout. Advance only once
                // per timestamp so its layout-stabilization loop converges.
                if *now > state.now {
                    shell.invalidate_layout();
                }
                if state.rows.values().any(|motion| motion.active(*now)) {
                    shell.request_redraw();
                }
            }
            state.now = state.now.max(*now);
        }
        let animating = state.animating;
        if animating {
            // Rows can cross during reordering. Last drawn is topmost, so it
            // receives pointer input first; hide the cursor from lower rows once captured.
            for ((child, tree), layout) in self
                .children
                .iter_mut()
                .zip(&mut tree.children)
                .zip(layout.children())
                .rev()
            {
                let effective_cursor = if shell.is_event_captured() {
                    mouse::Cursor::Unavailable
                } else {
                    cursor
                };
                child.as_widget_mut().update(
                    tree,
                    event,
                    layout,
                    effective_cursor,
                    renderer,
                    clipboard,
                    shell,
                    viewport,
                );
            }
        } else {
            for ((child, tree), layout) in self
                .children
                .iter_mut()
                .zip(&mut tree.children)
                .zip(layout.children())
            {
                let effective_cursor = if shell.is_event_captured() {
                    mouse::Cursor::Unavailable
                } else {
                    cursor
                };
                child.as_widget_mut().update(
                    tree,
                    event,
                    layout,
                    effective_cursor,
                    renderer,
                    clipboard,
                    shell,
                    viewport,
                );
            }
        }
    }

    fn mouse_interaction(
        &self,
        tree: &Tree,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
        renderer: &iced::Renderer,
    ) -> mouse::Interaction {
        self.children
            .iter()
            .zip(&tree.children)
            .zip(layout.children())
            .rev()
            .map(|((child, tree), layout)| {
                child
                    .as_widget()
                    .mouse_interaction(tree, layout, cursor, viewport, renderer)
            })
            .find(|interaction| *interaction != mouse::Interaction::None)
            .unwrap_or_default()
    }

    fn draw(
        &self,
        tree: &Tree,
        renderer: &mut iced::Renderer,
        theme: &iced::Theme,
        style: &renderer::Style,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
    ) {
        let layered = tree.state.downcast_ref::<State<Key>>().animating;
        for ((child, tree), layout) in self
            .children
            .iter()
            .zip(&tree.children)
            .zip(layout.children())
        {
            let draw = |renderer: &mut iced::Renderer| {
                child
                    .as_widget()
                    .draw(tree, renderer, theme, style, layout, cursor, viewport);
            };
            if layered {
                // A row can contain its own mesh/foreground layers. Isolate the
                // entire row (including its button background) so crossing rows
                // paint in the same order as reverse-order hit testing.
                if let Some(clip) = layout.bounds().intersection(viewport) {
                    renderer.with_layer(clip, draw);
                }
            } else {
                draw(renderer);
            }
        }
    }

    fn overlay<'a>(
        &'a mut self,
        tree: &'a mut Tree,
        layout: Layout<'a>,
        renderer: &iced::Renderer,
        viewport: &Rectangle,
        translation: Vector,
    ) -> Option<overlay::Element<'a, Message, iced::Theme, iced::Renderer>> {
        overlay::from_children(
            &mut self.children,
            tree,
            layout,
            renderer,
            viewport,
            translation,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use iced::{
        advanced::clipboard,
        widget::{button, mouse_area, space},
    };

    fn column_rows(rows: &[(usize, bool, f32)]) -> Element<'static, usize> {
        animated_column(
            rows.iter()
                .map(|&(id, animate, height)| {
                    (id, animate, space().width(200).height(height).into())
                })
                .collect(),
        )
    }

    fn child_ys(node: &layout::Node) -> Vec<f32> {
        node.children()
            .iter()
            .map(|child| child.bounds().y)
            .collect()
    }

    fn redraw(
        content: &mut Element<'static, usize>,
        tree: &mut Tree,
        node: &layout::Node,
        renderer: &iced::Renderer,
        viewport: &Rectangle,
        now: Instant,
    ) -> (window::RedrawRequest, bool, Vec<usize>) {
        let mut messages = Vec::new();
        let mut shell = Shell::new(&mut messages);
        content.as_widget_mut().update(
            tree,
            &Event::Window(window::Event::RedrawRequested(now)),
            Layout::new(node),
            mouse::Cursor::Unavailable,
            renderer,
            &mut clipboard::Null,
            &mut shell,
            viewport,
        );
        (shell.redraw_request(), shell.is_layout_invalid(), messages)
    }

    #[test]
    fn filtering_retargeting_and_reordering_follow_session_identity() {
        let renderer = crate::test_renderer::new(16.);
        let size = Size::new(200., 600.);
        let limits = layout::Limits::new(Size::ZERO, size);
        let viewport = Rectangle::with_size(size);

        let mut content = column_rows(&[
            (0, false, 36.),
            (11, true, 64.),
            (22, true, 80.),
            (33, true, 40.),
        ]);
        let mut tree = Tree::new(&content);
        let mut now = Instant::now();
        let node = content
            .as_widget_mut()
            .layout(&mut tree, &renderer, &limits);
        assert_eq!(child_ys(&node), [0., 36., 100., 180.]);
        now += Duration::from_millis(10);
        let (request, invalid, messages) =
            redraw(&mut content, &mut tree, &node, &renderer, &viewport, now);
        assert_eq!(request, window::RedrawRequest::Wait);
        assert!(!invalid);
        assert!(messages.is_empty());

        // Filter out 11. The heading snaps; surviving sessions start from their old positions.
        let filtered = [
            (99, false, 8.),
            (0, false, 36.),
            (22, true, 80.),
            (33, true, 40.),
        ];
        content = column_rows(&filtered);
        content.as_widget().diff(&mut tree);
        let node = content
            .as_widget_mut()
            .layout(&mut tree, &renderer, &limits);
        let initial = child_ys(&node);
        assert_eq!(initial[1], 8.);
        assert!((initial[2] - 100.).abs() < 0.5);
        assert!((initial[3] - 180.).abs() < 0.5);

        now += DURATION / 2;
        let (request, invalid, messages) =
            redraw(&mut content, &mut tree, &node, &renderer, &viewport, now);
        assert_eq!(request, window::RedrawRequest::NextFrame);
        assert!(invalid);
        assert!(messages.is_empty());
        let node = content
            .as_widget_mut()
            .layout(&mut tree, &renderer, &limits);
        let halfway = child_ys(&node);
        assert_eq!(halfway[1], 8.);
        assert!(halfway[2] > 44. && halfway[2] < 100.);
        assert!(halfway[3] > 124. && halfway[3] < 180.);

        // Retarget without jumping. Returning 11 is new, not an animation from stale state.
        let reordered = [
            (99, false, 36.),
            (33, true, 64.),
            (11, true, 80.),
            (22, true, 40.),
        ];
        content = column_rows(&reordered);
        content.as_widget().diff(&mut tree);
        let node = content
            .as_widget_mut()
            .layout(&mut tree, &renderer, &limits);
        let start_retarget = child_ys(&node);
        assert!((start_retarget[1] - halfway[3]).abs() < 0.5);
        assert_eq!(start_retarget[2], 100.);
        assert!((start_retarget[3] - halfway[2]).abs() < 0.5);

        now += DURATION / 2;
        let (request, invalid, _) =
            redraw(&mut content, &mut tree, &node, &renderer, &viewport, now);
        assert_eq!(request, window::RedrawRequest::NextFrame);
        assert!(invalid);
        let node = content
            .as_widget_mut()
            .layout(&mut tree, &renderer, &limits);
        let retargeted = child_ys(&node);
        assert!(retargeted[1] > 36. && retargeted[1] < halfway[3]);
        assert_eq!(retargeted[2], 100.);
        assert!(retargeted[3] > halfway[2] && retargeted[3] < 180.);

        now += DURATION / 2 + Duration::from_millis(20);
        let (request, invalid, _) =
            redraw(&mut content, &mut tree, &node, &renderer, &viewport, now);
        assert_eq!(request, window::RedrawRequest::Wait);
        let node = if invalid {
            content
                .as_widget_mut()
                .layout(&mut tree, &renderer, &limits)
        } else {
            node
        };
        assert_eq!(child_ys(&node), [0., 36., 100., 180.]);

        now += DURATION;
        let (request, invalid, _) =
            redraw(&mut content, &mut tree, &node, &renderer, &viewport, now);
        assert_eq!(request, window::RedrawRequest::Wait);
        assert!(!invalid);
    }

    #[test]
    fn virtual_viewport_changes_do_not_animate_scrolling_or_retain_old_rows() {
        let renderer = crate::test_renderer::new(16.);
        let size = Size::new(200., 800.);
        let limits = layout::Limits::new(Size::ZERO, size);
        let viewport = Rectangle::with_size(size);

        // The top spacer changes but surviving rows' content coordinates do not.
        let mut content = column_rows(&[(0, false, 500.), (50, true, 60.), (51, true, 60.)]);
        let mut tree = Tree::new(&content);
        let node = content
            .as_widget_mut()
            .layout(&mut tree, &renderer, &limits);
        assert_eq!(child_ys(&node), [0., 500., 560.]);

        content = column_rows(&[(0, false, 560.), (51, true, 60.), (52, true, 60.)]);
        content.as_widget().diff(&mut tree);
        let node = content
            .as_widget_mut()
            .layout(&mut tree, &renderer, &limits);
        assert_eq!(child_ys(&node), [0., 560., 620.]);
        let t1 = Instant::now() + DURATION / 2;
        let (request, invalid, _) =
            redraw(&mut content, &mut tree, &node, &renderer, &viewport, t1);
        assert_eq!(request, window::RedrawRequest::Wait);
        assert!(!invalid);

        // Unmounted row 50 must not fly in from its stale 500px position if remounted.
        content = column_rows(&[(0, false, 100.), (50, true, 60.)]);
        content.as_widget().diff(&mut tree);
        let node = content
            .as_widget_mut()
            .layout(&mut tree, &renderer, &limits);
        assert_eq!(child_ys(&node), [0., 100.]);
        let t2 = t1 + DURATION / 2;
        let (request, invalid, _) =
            redraw(&mut content, &mut tree, &node, &renderer, &viewport, t2);
        assert_eq!(request, window::RedrawRequest::Wait);
        assert!(!invalid);

        content = column_rows(&[]);
        content.as_widget().diff(&mut tree);
        let node = content
            .as_widget_mut()
            .layout(&mut tree, &renderer, &limits);
        assert!(node.children().is_empty());
        let (request, invalid, _) = redraw(
            &mut content,
            &mut tree,
            &node,
            &renderer,
            &viewport,
            t2 + DURATION,
        );
        assert_eq!(request, window::RedrawRequest::Wait);
        assert!(!invalid);
    }

    fn buttons(rows: &[(usize, f32)]) -> Element<'static, usize> {
        animated_column(
            rows.iter()
                .map(|&(id, height)| {
                    (
                        id,
                        true,
                        mouse_area(button("session").width(200).height(height).on_press(id))
                            .on_right_press(id + 100)
                            .into(),
                    )
                })
                .collect(),
        )
    }

    #[test]
    fn crossing_wave_and_idle_rows_paint_in_hit_test_order() {
        use crate::session_wave::{self, Status};
        use iced::Color;
        let idle = Color::from_rgb8(20, 70, 100);
        let rows = |order: &[usize]| {
            animated_column(
                order
                    .iter()
                    .map(|&id| {
                        let (status, color) = if id == 1 {
                            (Status::Working, Color::from_rgb8(80, 20, 40))
                        } else {
                            (Status::Idle, idle)
                        };
                        let button = crate::theme::button(session_wave::wave(
                            space().width(200).height(60),
                            status,
                            crate::theme::default_colors(),
                            0.,
                        ))
                        .padding(0)
                        .on_press(id)
                        .style(move |_, _| iced::widget::button::Style {
                            background: Some(color.into()),
                            ..Default::default()
                        });
                        (id, true, mouse_area(button).on_right_press(id + 100).into())
                    })
                    .collect(),
            )
        };
        let mut renderer = crate::test_renderer::new(16.);
        let size = Size::new(200., 160.);
        let viewport = Rectangle::with_size(size);
        let limits = layout::Limits::new(Size::ZERO, size);
        let mut content = rows(&[2, 1]);
        let mut tree = Tree::new(&content);
        content
            .as_widget_mut()
            .layout(&mut tree, &renderer, &limits);
        content = rows(&[1, 2]);
        content.as_widget().diff(&mut tree);
        let start = tree.state.downcast_ref::<State<usize>>().now;
        content
            .as_widget_mut()
            .layout(&mut tree, &renderer, &limits);
        tree.state.downcast_mut::<State<usize>>().now = start + DURATION / 2;
        let node = content
            .as_widget_mut()
            .layout(&mut tree, &renderer, &limits);
        let overlap = node.children()[0]
            .bounds()
            .intersection(&node.children()[1].bounds())
            .expect("crossing rows overlap");
        let point = overlap.center();
        renderer.reset(viewport);
        content.as_widget().draw(
            &tree,
            &mut renderer,
            &crate::theme::app(),
            &renderer::Style {
                text_color: crate::theme::default_colors().text,
            },
            Layout::new(&node),
            mouse::Cursor::Unavailable,
            &viewport,
        );
        let pixels =
            crate::test_renderer::screenshot(&mut renderer, Size::new(200, 160), 1., Color::BLACK);
        let pixel = &pixels[(point.y as usize * 200 + point.x as usize) * 4..][..4];
        assert!(
            pixel
                .iter()
                .zip(idle.into_rgba8())
                .all(|(actual, expected)| actual.abs_diff(expected) <= 1),
            "the later idle row must cover the earlier wave, not be tinted by it: {pixel:?}"
        );
        let mut messages = vec![];
        for event in [
            Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)),
            Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)),
            Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Right)),
        ] {
            content.as_widget_mut().update(
                &mut tree,
                &event,
                Layout::new(&node),
                mouse::Cursor::Available(point),
                &renderer,
                &mut clipboard::Null,
                &mut Shell::new(&mut messages),
                &viewport,
            );
        }
        assert_eq!(
            messages,
            [2, 102],
            "the visually topmost row owns both hits"
        );
    }

    #[test]
    fn animation_frames_move_hit_targets_and_stop_requesting_redraws() {
        let mut renderer = crate::test_renderer::new(16.);
        let limits = layout::Limits::new(Size::ZERO, Size::new(200., 400.));
        let viewport = Rectangle::with_size(Size::new(200., 400.));
        let mut content = buttons(&[(1, 80.), (2, 80.), (3, 40.)]);
        let mut tree = Tree::new(&content);
        content
            .as_widget_mut()
            .layout(&mut tree, &renderer, &limits);
        content = buttons(&[(3, 40.)]);
        content.as_widget().diff(&mut tree);
        let start = Instant::now();
        let node = content
            .as_widget_mut()
            .layout(&mut tree, &renderer, &limits);
        assert!((node.children()[0].bounds().y - 160.).abs() < 0.5);
        assert_eq!(
            node.size().height,
            40.,
            "scroll extent uses the final layout"
        );

        let mid = start + DURATION / 2;
        let (request, invalid, messages) =
            redraw(&mut content, &mut tree, &node, &renderer, &viewport, mid);
        assert_eq!(request, window::RedrawRequest::NextFrame);
        assert!(invalid);
        assert!(messages.is_empty());
        let node = content
            .as_widget_mut()
            .layout(&mut tree, &renderer, &limits);
        let (_, repeat_invalid, messages) =
            redraw(&mut content, &mut tree, &node, &renderer, &viewport, mid);
        assert!(
            !repeat_invalid,
            "repeated redraw must converge after relayout"
        );
        assert!(messages.is_empty());

        let row = node.children()[0].bounds();
        assert!(
            row.y > 0. && row.y < 160.,
            "row moves toward its final position"
        );
        // Input follows the row's current position, not its old/final layout.
        let cursor = mouse::Cursor::Available(row.center());
        let mut clicked = Vec::new();
        for event in [
            mouse::Event::ButtonPressed(mouse::Button::Left),
            mouse::Event::ButtonReleased(mouse::Button::Left),
        ] {
            content.as_widget_mut().update(
                &mut tree,
                &Event::Mouse(event),
                Layout::new(&node),
                cursor,
                &renderer,
                &mut clipboard::Null,
                &mut Shell::new(&mut clicked),
                &viewport,
            );
        }
        assert_eq!(clicked, [3]);
        content.as_widget().draw(
            &tree,
            &mut renderer,
            &iced::Theme::Dark,
            &renderer::Style {
                text_color: iced::Color::WHITE,
            },
            Layout::new(&node),
            cursor,
            &viewport,
        );

        let done = start + DURATION + Duration::from_millis(20);
        let (request, invalid, messages) =
            redraw(&mut content, &mut tree, &node, &renderer, &viewport, done);
        assert_eq!(request, window::RedrawRequest::Wait);
        assert!(messages.is_empty());
        let node = if invalid {
            content
                .as_widget_mut()
                .layout(&mut tree, &renderer, &limits)
        } else {
            node
        };
        assert_eq!(
            node.children()[0].bounds().y,
            0.,
            "row reaches its final position"
        );

        let (request, invalid, messages) = redraw(
            &mut content,
            &mut tree,
            &node,
            &renderer,
            &viewport,
            done + DURATION,
        );
        assert_eq!(request, window::RedrawRequest::Wait);
        assert!(!invalid);
        assert!(messages.is_empty());
    }
}
