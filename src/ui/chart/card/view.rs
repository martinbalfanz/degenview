//! What a frame shows: the slice of the bars in view, the price range it is scaled to, and the
//! plot area under the header.

use super::*;
use crate::model::chart::snapshot::framing::Base;
use crate::model::chart::viewport::zoom::{self, Selection, Slots};
use crate::model::chart::viewport::{HorizontalViewport, VerticalViewport};

/// The geometry of the last frame, as a test needs it to aim a pointer.
#[cfg(test)]
#[derive(Clone, Copy)]
pub(super) struct Probe {
    pub(super) plot: Rect,
    pub(super) start: usize,
    pub(super) lead: f32,
    pub(super) slot_width: f32,
    pub(super) minimum: f64,
    pub(super) maximum: f64,
}

/// The visible slice of the data and the scales that map it onto the plot.
pub(super) struct View {
    pub(super) start: usize,
    pub(super) end: usize,
    pub(super) scale: PriceScale,
    pub(super) slot_width: f32,
    pub(super) lead: f32,
    /// The free slots kept past the newest bar.
    pub(super) reserved: usize,
    /// The script bars on screen: what every script value range is fitted to.
    pub(super) visible: VisibleBars,
}

/// What frames a view besides the data: the bars and prices the viewer chose, the free slots
/// past the newest bar and how far the overlay scripts reach. The live chart frames itself ([`ChartCard::framing`]); a
/// snapshot may be framed otherwise without touching the card.
#[derive(Clone, Copy)]
pub(super) struct Framing<'a> {
    pub(super) viewport: &'a ChartViewport,
    pub(super) extent: &'a OverlayExtent,
    /// The free slots past the newest bar. The viewport's offset counts from them, so a
    /// snapshot framed against a view's slots keeps them whatever it leaves out.
    pub(super) reserved: usize,
}

/// Where a view's bars and prices lie on its plot, in points: what a rectangle drawn over the
/// plot is read against, and what a picture of the chart is framed by.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ViewGeometry {
    /// The first bar drawn and one past the last.
    pub start: usize,
    pub end: usize,
    /// Slots between the plot's left edge and the first drawn bar's own slot.
    pub lead: f32,
    /// Points per bar slot.
    pub slot_width: f32,
    /// The prices at the bottom and top of the price scale.
    pub minimum: f64,
    pub maximum: f64,
    pub logarithmic: bool,
    pub plot: Rect,
    /// What the header covers of the plot's top: the price scale starts below it.
    pub top_inset: f32,
    /// The bars the chart holds, and the free slots kept past the newest.
    pub total: usize,
    pub reserved: usize,
}

impl ViewGeometry {
    pub(super) fn slots(&self) -> Slots {
        Slots {
            first: self.start as f64 - f64::from(self.lead),
            left: f64::from(self.plot.left()),
            width: f64::from(self.slot_width),
        }
    }

    fn scale(&self) -> PriceScale {
        PriceScale {
            minimum: self.minimum,
            maximum: self.maximum,
            top: self.plot.top() + self.top_inset,
            height: (self.plot.height() - self.top_inset).max(1.0),
            logarithmic: self.logarithmic,
            mode: PriceScaleMode::Regular,
            reference: None,
        }
    }

    /// The prices between `selection`'s top and bottom, if it is tall enough to choose any and
    /// they can be drawn.
    pub(super) fn zoomed_prices(&self, selection: &Selection) -> Option<PriceRange> {
        let scale = self.scale();
        selection
            .spans_price()
            .then(|| {
                zoom::price_range(
                    scale.price(selection.top),
                    scale.price(selection.bottom),
                    self.logarithmic,
                )
            })
            .flatten()
    }

    /// The bars across `selection`, kept to a chart's own limits (what Zoom In shows). `None` for
    /// a rectangle too narrow to be a choice.
    pub(super) fn zoomed_bars(&self, selection: &Selection) -> Option<HorizontalViewport> {
        zoom::horizontal(selection, self.slots(), self.total, self.reserved)
    }

    /// The view as the Studio reframes it: where it starts, how many slots it spans across the
    /// plot, the prices it shows and the plot's size. Drawing the chart with
    /// `Framing::default().viewport(&base, plot)`, drawn with
    /// [`SnapshotFrame::exactly`](super::SnapshotFrame::exactly), shows what this shows.
    pub fn framing_base(&self) -> Base {
        let slots = f64::from(self.plot.width() / self.slot_width);
        let first = self.start as f64 - f64::from(self.lead);
        Base {
            start_bar_center: first + slots / 2.0,
            bars_in_view: slots,
            price: PriceRange::new(self.minimum, self.maximum),
            logarithmic: self.logarithmic,
            total_bars: self.total,
            reserved: self.reserved,
            plot: self.plot.size(),
        }
    }

    /// The viewport that shows exactly what `selection` (a rectangle on the plot) covers: the bars
    /// across it, however few, and the prices between its edges as a manual range (autoscale when
    /// it is too flat to choose any). Reads, never changes, the chart it was measured on. It
    /// reserves no slots: draw it with [`SnapshotFrame::exactly`](super::SnapshotFrame::exactly).
    pub fn viewport_for(&self, selection: &Selection) -> Option<ChartViewport> {
        let horizontal = zoom::portion(selection, self.slots(), self.total)?;
        Some(ChartViewport {
            horizontal,
            vertical: VerticalViewport {
                manual: self.zoomed_prices(selection),
                ..VerticalViewport::default()
            },
        })
    }
}

impl View {
    pub(super) fn preview_index(
        &self,
        bars: &[Kline],
        plot: Rect,
        preview: crate::model::yahoo::preview::Preview,
    ) -> Option<usize> {
        preview_index(
            &bars[self.start..self.end],
            self.end == bars.len(),
            plot,
            self.slot_width,
            self.lead,
            preview,
        )
    }

    /// Live crosshair time mapping includes a visible provisional tail; other
    /// projections and navigation retain the authoritative series.
    pub(super) fn hover_axis<'a>(
        &self,
        bars: &'a [Kline],
        plot: Rect,
        preview: Option<crate::model::yahoo::preview::Preview>,
    ) -> crate::model::chart::sync::TimeAxis<'a> {
        if let Some(preview) = preview
            && self.preview_index(bars, plot, preview) == Some(self.end - self.start)
        {
            return crate::model::chart::sync::TimeAxis::with_preview_tail(
                bars,
                preview.open_time,
                preview.end_time,
            );
        }
        crate::model::chart::sync::TimeAxis::new(bars)
    }

    /// Where this view lies on `plot`.
    pub(super) fn geometry(&self, plot: Rect, total: usize) -> ViewGeometry {
        ViewGeometry {
            start: self.start,
            end: self.end,
            lead: self.lead,
            slot_width: self.slot_width,
            minimum: self.scale.minimum,
            maximum: self.scale.maximum,
            logarithmic: self.scale.logarithmic,
            plot,
            top_inset: self.scale.top - plot.top(),
            total,
            reserved: self.reserved,
        }
    }

    pub(super) fn projection<'a>(
        &'a self,
        plot: Rect,
        candles: &'a [Kline],
        format: PriceFormat,
        ctx: &egui::Context,
    ) -> Projection<'a> {
        Projection {
            plot,
            pixels_per_point: ctx.pixels_per_point(),
            measure: TextMeasure::new(ctx),
            format,
            scale: &self.scale,
            times: TimeIndex::new(candles),
            start: self.start,
            slot_width: self.slot_width,
            lead: self.lead,
        }
    }
}

/// The next preview occupies one visible slot, including across a market gap.
fn preview_index(
    shown: &[Kline],
    at_end: bool,
    plot: Rect,
    width: f32,
    lead: f32,
    preview: crate::model::yahoo::preview::Preview,
) -> Option<usize> {
    if !at_end || !width.is_finite() || width <= 0.0 || !lead.is_finite() {
        return None;
    }
    let last = shown.last()?;
    let index = if last.open_time == preview.open_time {
        shown.len() - 1
    } else if preview.is_next_after(last) {
        shown.len()
    } else {
        return None;
    };
    let x = plot.left() + width * (index as f32 + 0.5 + lead);
    plot.x_range().contains(x).then_some(index)
}

/// Keep the existing pan/zoom unless a live-edge chart has no room for the
/// observed next bucket. Shift only the display window by one slot, without
/// changing saved viewport state or the authoritative bar count.
fn preview_window(
    bars: &[Kline],
    horizontal: HorizontalViewport,
    reserved: usize,
    preview: Option<crate::model::yahoo::preview::Preview>,
) -> Window {
    let len = bars.len();
    let window =
        chart::canvas::visible_window(len, horizontal.visible, horizontal.right_offset, reserved);
    let next = preview
        .zip(bars.last())
        .is_some_and(|(preview, last)| preview.is_next_after(last));
    let next_center = window.count() as f32 + 0.5 + window.lead;
    if next
        && window.end == len
        && horizontal.right_offset <= 0.0
        && next_center > window.slots as f32
    {
        let mut shifted = chart::canvas::visible_window(
            len + 1,
            horizontal.visible,
            horizontal.right_offset,
            reserved,
        );
        shifted.start = shifted.start.min(len);
        shifted.end = shifted.end.min(len);
        if shifted.start < shifted.end {
            return shifted;
        }
    }
    window
}

impl ChartCard {
    /// Tells the card how much of the plot's top the header covers (zero when there is none). The
    /// plot reaches the card's top edge; the price scale starts below the header.
    pub fn set_top_inset(&mut self, inset: f32) {
        self.top_inset = inset.max(0.0);
    }

    /// `plot` less the part the header covers: what top-anchored readouts and tags are placed in.
    pub(in crate::ui) fn below_header(&self, plot: Rect) -> Rect {
        Rect::from_min_max(
            Pos2::new(plot.min.x, (plot.min.y + self.top_inset).min(plot.max.y)),
            plot.max,
        )
    }

    /// The live chart's own framing: its viewport and the extent its scripts last reached.
    pub(super) fn framing(&self) -> Framing<'_> {
        Framing {
            viewport: &self.viewport,
            extent: &self.script_extent,
            reserved: self.reserved_slots(),
        }
    }

    /// Visible range and price scale for `framing`'s pan/zoom, if anything is shown.
    pub(super) fn view(
        &self,
        framing: Framing,
        candles: &[Kline],
        (plot, top_inset): (Rect, f32),
        mode: PriceScaleMode,
        chart_type: ChartType,
    ) -> Option<View> {
        self.view_with_preview(
            framing,
            candles,
            (plot, top_inset),
            mode,
            chart_type,
            None,
            Default::default(),
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn view_with_preview(
        &self,
        framing: Framing,
        candles: &[Kline],
        (plot, top_inset): (Rect, f32),
        mode: PriceScaleMode,
        chart_type: ChartType,
        preview: Option<crate::model::yahoo::preview::Preview>,
        levels: crate::model::yahoo::preview::SessionLevels,
    ) -> Option<View> {
        let window = preview_window(
            candles,
            framing.viewport.horizontal,
            framing.reserved,
            preview,
        );
        let (start, end) = (window.start, window.end);
        let shown = &candles[start..end];
        if shown.is_empty() {
            return None;
        }
        let (mut low, mut high) = self.value_range(shown, chart_type);
        if let Some(preview) = preview
            && preview_index(
                shown,
                end == candles.len(),
                plot,
                self.slot_width(framing, plot),
                window.lead,
                preview,
            )
            .is_some()
        {
            low = low.min(preview.low);
            high = high.max(preview.high);
        }
        if end == candles.len() {
            for price in levels.prices() {
                low = low.min(price);
                high = high.max(price);
            }
        }
        if low > high {
            (low, high) = (0.0, 1.0);
        }
        // Every line has to fit, not only the first choice the candles come from.
        let (from, to) = (shown[0].open_time, shown[shown.len() - 1].open_time);
        for line in &self.series {
            for candle in self
                .series_points(line)
                .filter(|candle| (from..=to).contains(&candle.open_time))
            {
                low = low.min(candle.low);
                high = high.max(candle.high);
            }
        }
        // So does every comparison line drawn on the chart's own scale, rebased as it will be drawn.
        let reference = chart::price_scale::reference_from(shown[0].close);
        if let Some((from, to)) = self
            .overlay_frame(candles, start, end, chart_type, reference)
            .extent()
        {
            low = low.min(from);
            high = high.max(to);
        }
        // Whatever an overlay script draws has to fit too.
        for value in &framing.extent.values {
            low = low.min(*value);
            high = high.max(*value);
        }
        // A logarithm takes no price at or below zero. Such a view is drawn linear, the mode
        // staying chosen so the log scale comes back with the data.
        let logarithmic = mode.is_logarithmic() && chart::price_scale::can_draw_logarithmic(low);
        let (minimum, maximum) =
            chart::canvas::price_range(low, high, self.appearance.canvas.margins, logarithmic);
        let PriceRange { minimum, maximum } = framing
            .viewport
            .vertical
            .resolve(PriceRange::new(minimum, maximum), logarithmic);
        Some(View {
            start,
            end,
            scale: PriceScale {
                minimum,
                maximum,
                // Below what covers the plot's top, so the bars clear the header by default.
                top: plot.top() + top_inset,
                height: (plot.height() - top_inset).max(1.0),
                logarithmic,
                mode,
                // Percent and Indexed measure from the first bar shown, so a pan moves the
                // reference and the axis follows; the map itself does not change.
                reference,
            },
            slot_width: self.slot_width(framing, plot),
            lead: window.lead,
            reserved: framing.reserved,
            visible: VisibleBars::from_window(window, candles.len()),
        })
    }

    /// The open times of the first and last candle the plot shows: what `chart.left_visible_bar_time`
    /// and `chart.right_visible_bar_time` read. A run that reads them is given this range.
    pub(crate) fn visible_open_range(&self, candles: &[Kline]) -> Option<(i64, i64)> {
        let window = self.window(self.framing(), candles.len());
        candles
            .get(window.start..window.end)
            .and_then(|visible| Some((visible.first()?.open_time, visible.last()?.open_time)))
    }

    /// The bars the plot shows out of `len`, and where they sit in its slots.
    fn window(&self, framing: Framing, len: usize) -> Window {
        chart::canvas::visible_window(
            len,
            framing.viewport.horizontal.visible,
            framing.viewport.horizontal.right_offset,
            framing.reserved,
        )
    }

    /// The prices the main series spans over `shown`, which the scale has to reach. Only what is
    /// drawn counts: a line chart follows its one value, not the bars' wicks.
    pub(super) fn value_range(&self, shown: &[Kline], chart_type: ChartType) -> (f64, f64) {
        let style = &self.appearance.style;
        let reach = |value: fn(&Kline) -> f64| {
            shown
                .iter()
                .map(value)
                .filter(|value| value.is_finite())
                .fold((f64::MAX, f64::MIN), |(low, high), value| {
                    (low.min(value), high.max(value))
                })
        };
        match chart_type.data_class() {
            DataClass::StandardLine => match chart_type {
                ChartType::HlcArea => {
                    let (low, _) = reach(|bar| bar.low);
                    let (_, high) = reach(|bar| bar.high);
                    (low, high)
                }
                _ => {
                    let source = style.value_source();
                    shown
                        .iter()
                        .map(|bar| source.value(bar))
                        .filter(|value| value.is_finite())
                        .fold((f64::MAX, f64::MIN), |(low, high), value| {
                            (low.min(value), high.max(value))
                        })
                }
            },
            // The wicks are drawn to the open and close when a bar's own high and low stop short.
            _ => shown
                .iter()
                .map(|bar| chart::look::drawn_extremes(bar.open, bar.high, bar.low, bar.close))
                .filter(|(high, low)| high.is_finite() && low.is_finite())
                .fold((f64::MAX, f64::MIN), |(low, high), drawn| {
                    (low.min(drawn.1), high.max(drawn.0))
                }),
        }
    }

    /// The width of one candle slot: the plot shared by the visible candles and the free slots an
    /// overlay script reserves past the last one.
    pub(super) fn slot_width(&self, framing: Framing, plot: Rect) -> f32 {
        plot.width() / (framing.viewport.horizontal.visible + framing.reserved) as f32
    }

    /// Back to the newest bars at the natural scale, autoscale on.
    pub fn reset_view(&mut self) {
        self.viewport.reset();
        self.gesture = None;
        self.newest_bar = None;
        self.forget_zoom_history();
    }

    /// Drops a drawing being placed or moved, and the Demonstration marks: their anchors belong
    /// to the market that was shown.
    pub fn abort_drawing(&mut self) {
        self.layer.abandon();
        self.demo.clear();
    }

    /// Whether the price axis follows the bars on screen (no range placed by dragging).
    #[cfg(test)]
    pub(crate) fn prices_are_autoscaled(&self) -> bool {
        self.viewport.vertical.manual.is_none()
    }

    /// Places the price range as a drag of the chart would.
    #[cfg(test)]
    pub(crate) fn place_prices_for_test(&mut self, minimum: f64, maximum: f64) {
        self.viewport.vertical.manual = Some(crate::model::chart::viewport::PriceRange::new(
            minimum, maximum,
        ));
    }

    /// Price scale back to autoscale at the natural zoom, leaving the time window where it is.
    pub fn reset_price_scale(&mut self) {
        self.viewport.vertical.reset();
    }
}

#[cfg(test)]
#[test]
fn yahoo_preview_slot_requires_visible_space_but_allows_session_gaps() {
    use crate::model::yahoo::preview::Preview;
    let rest = Kline {
        open_time: 0,
        close_time: 299_999,
        open: 100.0,
        high: 102.0,
        low: 98.0,
        close: 101.0,
        volume: 100.0,
    };
    let preview = Preview {
        open_time: 300_000,
        end_time: 600_000,
        open: 105.0,
        high: 105.0,
        low: 105.0,
        close: 105.0,
    };
    let plot = Rect::from_min_size(Pos2::ZERO, Vec2::new(30.0, 100.0));
    let bars = [rest];
    assert_eq!(
        preview_index(&bars, true, plot, 10.0, 0.0, preview),
        Some(1)
    );
    assert_eq!(preview_index(&bars, true, plot, 30.0, 0.0, preview), None);
    assert_eq!(preview_index(&bars, false, plot, 10.0, 0.0, preview), None);
    assert_eq!(
        preview_index(
            &bars,
            true,
            plot,
            10.0,
            0.0,
            Preview {
                open_time: 900_000,
                end_time: 1_200_000,
                ..preview
            }
        ),
        Some(1)
    );
}

#[cfg(test)]
#[test]
fn yahoo_zero_margin_preview_reserves_one_slot_only_at_live_edge() {
    use crate::model::yahoo::preview::Preview;
    let bars: Vec<_> = (0..30)
        .map(|i| Kline {
            open_time: i * 300_000,
            close_time: (i + 1) * 300_000 - 1,
            open: 100.0,
            high: 102.0,
            low: 98.0,
            close: 101.0,
            volume: 100.0,
        })
        .collect();
    let preview = Preview {
        open_time: 30 * 300_000,
        end_time: 31 * 300_000,
        open: 105.0,
        high: 105.0,
        low: 105.0,
        close: 105.0,
    };
    let live = HorizontalViewport {
        visible: 20,
        right_offset: 0.0,
    };
    let normal = preview_window(&bars, live, 0, None);
    let shifted = preview_window(&bars, live, 0, Some(preview));
    assert_eq!((shifted.start, shifted.end), (normal.start + 1, normal.end));
    let plot = Rect::from_min_size(Pos2::ZERO, Vec2::new(200.0, 100.0));
    assert_eq!(
        preview_index(
            &bars[shifted.start..shifted.end],
            true,
            plot,
            10.0,
            shifted.lead,
            preview
        ),
        Some(19)
    );
    assert_eq!(
        preview_window(&bars, live, 5, Some(preview)),
        preview_window(&bars, live, 5, None)
    );
    let history = HorizontalViewport {
        visible: 20,
        right_offset: 3.0,
    };
    assert_eq!(
        preview_window(&bars, history, 0, Some(preview)),
        preview_window(&bars, history, 0, None)
    );
}
