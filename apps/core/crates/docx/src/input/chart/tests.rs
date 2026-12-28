use super::*;

#[test]
fn stack_percentages_keep_gaps_and_separate_each_side_of_zero() {
    let mut chart = ChartSpec::sample(ChartType::ColumnStacked);
    chart.series[0].values = vec![Some(3.), None, Some(0.)];
    chart.series[1].values = vec![Some(-7.), Some(-1.), None, Some(2.)];
    chart.series[2].values = vec![Some(1.), Some(-3.)];
    normalize_stack(&mut chart);
    assert_eq!(chart.series[0].values, [Some(0.75), None, Some(0.)]);
    assert_eq!(chart.series[1].values, [Some(-1.), Some(-0.25), None, Some(1.)]);
    assert_eq!(chart.series[2].values, [Some(0.25), Some(-0.75)]);
}

#[test]
fn editable_chart_profiles_reopen_with_their_values_and_options() {
    for kind in ChartType::ALL {
        let mut chart = ChartSpec::sample(kind);
        chart.title = Some("Wind < 10 & rain".into());
        chart.data_labels = true;
        chart.series[0].fill = Some(Rgb(10, 20, 30));
        chart.series[0].values[1] = None;
        chart.series[0].markers = Some(false);
        chart.series[0].labels = Some(true);
        chart.series[0].fmt = Some("0.00".into());
        chart.val_axis.title = Some("Day".into());
        let wire = crate::chart_output::package_part(&chart);
        let reopened = parse(&wire).unwrap_or_else(|| panic!("{kind:?} must reopen through the native reader"));
        assert_eq!(reopened.series[0].fill, chart.series[0].fill);
        assert_eq!(reopened.series[0].values, chart.series[0].values);
        assert_eq!(reopened.title, chart.title);
        assert!(reopened.data_labels);
        let unknown = String::from_utf8(wire).unwrap().replace("</c:chartSpace>", "<c:externalData r:id=\"rIdWorkbook\"/></c:chartSpace>");
        assert!(parse(unknown.as_bytes()).is_none(), "{kind:?} workbook linkage must be preserved by the full reader");
    }
}
