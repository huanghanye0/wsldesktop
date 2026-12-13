use gpui_kit::{
    App, Bounds, Entity, Pixels, Window,
    component::table::{TableDelegate, TableState},
    px,
};

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ColumnSpec {
    pub min_em: f32,
    pub weight: f32,
}

impl ColumnSpec {
    pub const fn new(min_em: f32, weight: f32) -> Self {
        Self { min_em, weight }
    }

    pub fn min_width(self, font_size: Pixels) -> Pixels {
        (font_size * self.min_em).max(px(40.))
    }
}

pub fn resolve_column_widths(
    specs: &[ColumnSpec],
    font_size: Pixels,
    available_width: Option<Pixels>,
) -> Vec<Pixels> {
    let mins: Vec<f32> = specs
        .iter()
        .map(|spec| f32::from(spec.min_width(font_size)).floor())
        .collect();
    let total_min: f32 = mins.iter().sum();
    let Some(available) = available_width.map(|width| f32::from(width).floor()) else {
        return mins.into_iter().map(px).collect();
    };
    let extra = available - total_min;
    if extra <= 0. {
        return mins.into_iter().map(px).collect();
    }
    let total_weight: f32 = specs.iter().map(|spec| spec.weight.max(0.)).sum();
    if total_weight <= 0. {
        return mins.into_iter().map(px).collect();
    }
    let mut widths: Vec<f32> = specs
        .iter()
        .zip(mins.iter())
        .map(|(spec, &min)| min + (extra * (spec.weight.max(0.) / total_weight)).floor())
        .collect();
    let allocated: f32 = widths.iter().sum();
    let remainder = (available - allocated).max(0.);
    if remainder > 0.
        && let Some(last) = specs.iter().rposition(|spec| spec.weight > 0.)
    {
        widths[last] += remainder;
    }
    widths.into_iter().map(px).collect()
}

#[derive(Clone, Debug, Default)]
pub struct ResponsiveColumns {
    available_width: Option<Pixels>,
}

impl ResponsiveColumns {
    pub fn needs_update(&self, width: Pixels) -> bool {
        width > px(1.)
            && self
                .available_width
                .is_none_or(|prev| (prev - width).abs() > px(1.))
    }

    pub fn set_available_width(&mut self, width: Pixels) -> bool {
        if !self.needs_update(width) {
            return false;
        }
        self.available_width = Some(width);
        true
    }

    pub fn width_for(&self, specs: &[ColumnSpec], col_ix: usize, font_size: Pixels) -> Pixels {
        let widths = resolve_column_widths(specs, font_size, self.available_width);
        widths
            .get(col_ix)
            .copied()
            .unwrap_or_else(|| specs[col_ix].min_width(font_size))
    }
}

pub fn sync_table_width<D: TableDelegate>(
    table: Entity<TableState<D>>,
    inset: Pixels,
    needs_update: fn(&D, Pixels) -> bool,
    apply_width: fn(&mut D, Pixels) -> bool,
) -> impl FnOnce(Bounds<Pixels>, &mut Window, &mut App) + 'static {
    move |bounds, window, cx| {
        let inner = (bounds.size.width - inset).max(px(0.));
        if needs_update(table.read(cx).delegate(), inner) {
            let weak = table.downgrade();
            window.defer(cx, move |_, cx| {
                let _ = weak.update(cx, |table, cx| {
                    if apply_width(table.delegate_mut(), inner) {
                        table.refresh(cx);
                    }
                });
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SPECS: [ColumnSpec; 3] = [
        ColumnSpec::new(10., 1.),
        ColumnSpec::new(12., 2.),
        ColumnSpec::new(8., 1.),
    ];

    #[test]
    fn narrow_or_unmeasured_width_uses_minimum_column_widths() {
        let font = px(14.);
        let unmeasured = resolve_column_widths(&SPECS, font, None);
        assert_eq!(unmeasured, vec![px(140.), px(168.), px(112.)]);

        let narrow = resolve_column_widths(&SPECS, font, Some(px(300.)));
        assert_eq!(narrow, unmeasured);
    }

    #[test]
    fn wide_container_expands_and_shrinks_columns_proportionally() {
        let font = px(14.);
        let wide = resolve_column_widths(&SPECS, font, Some(px(1000.)));
        let wide_sum: f32 = wide.iter().map(|w| f32::from(*w)).sum();
        assert_eq!(wide_sum, 1000.);
        assert!(wide[1] > wide[0]);
        assert!(wide[0] > px(140.));

        let medium = resolve_column_widths(&SPECS, font, Some(px(700.)));
        let medium_sum: f32 = medium.iter().map(|w| f32::from(*w)).sum();
        assert_eq!(medium_sum, 700.);
        for (m, w) in medium.iter().zip(wide.iter()) {
            assert!(m < w);
        }
    }

    #[test]
    fn responsive_columns_ignores_zero_and_subpixel_jitter() {
        let mut columns = ResponsiveColumns::default();
        assert!(!columns.set_available_width(px(0.)));
        assert!(!columns.set_available_width(px(1.)));
        assert!(columns.set_available_width(px(800.)));
        assert!(!columns.set_available_width(px(800.5)));
        assert!(columns.set_available_width(px(1200.)));
        assert!(columns.set_available_width(px(640.)));
    }
}
