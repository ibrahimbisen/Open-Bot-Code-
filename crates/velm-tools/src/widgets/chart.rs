//! Charts: a `vellum_chart::ChartSpec` stored as a serde_json token (`crates/vellum-app/src/chart.rs`).

use serde_json::{Value, json};
use vellum_chart::chart::{Grouping, Orientation};
use vellum_chart::{ChartData, ChartKind, ChartSpec, Dataset, LabelPolicy, LegendPosition, PointSeries, PointSet, Series};

use crate::answer::{Failure, Outcome};
use crate::args::{Obj, index_path};

pub const KINDS: &[&str] = &[
    "bar",
    "stacked_bar",
    "horizontal_bar",
    "stacked_horizontal_bar",
    "line",
    "area",
    "stacked_area",
    "pie",
    "donut",
    "scatter",
];
pub const LEGENDS: &[&str] = &["top", "bottom", "left", "right", "none"];
pub const VALUE_LABELS: &[&str] = &["none", "endpoints", "extremes", "all"];

const MAX_SERIES: usize = 24;
const MAX_POINTS: usize = 1000;

/// The fields a chart item takes when it is made, and in an update's `chart` object.
pub const FIELDS: &[&str] = &["chart", "categories", "series", "legend", "value_labels", "gridlines"];

pub fn encode(spec: &ChartSpec) -> String {
    serde_json::to_string(spec).unwrap_or_default()
}

pub fn decode(token: &str) -> Option<ChartSpec> {
    serde_json::from_str(token).ok()
}

fn kind_of(name: &str) -> ChartKind {
    match name {
        "stacked_bar" => ChartKind::stacked_bar(),
        "horizontal_bar" => ChartKind::horizontal_bar(),
        "stacked_horizontal_bar" => ChartKind::Bar { orientation: Orientation::Horizontal, grouping: Grouping::Stacked },
        "line" => ChartKind::line(),
        "area" => ChartKind::area(),
        "stacked_area" => ChartKind::Area { stacked: true },
        "pie" => ChartKind::pie(),
        "donut" => ChartKind::donut(),
        "scatter" => ChartKind::Scatter,
        _ => ChartKind::bar(),
    }
}

pub fn kind_name(kind: &ChartKind) -> &'static str {
    match kind {
        ChartKind::Bar { orientation: Orientation::Vertical, grouping: Grouping::Grouped } => "bar",
        ChartKind::Bar { orientation: Orientation::Vertical, grouping: Grouping::Stacked } => "stacked_bar",
        ChartKind::Bar { orientation: Orientation::Horizontal, grouping: Grouping::Grouped } => "horizontal_bar",
        ChartKind::Bar { orientation: Orientation::Horizontal, grouping: Grouping::Stacked } => "stacked_horizontal_bar",
        ChartKind::Line { .. } => "line",
        ChartKind::Area { stacked: false } => "area",
        ChartKind::Area { stacked: true } => "stacked_area",
        ChartKind::Scatter => "scatter",
        ChartKind::Pie { donut_ratio } if *donut_ratio > 0.0 => "donut",
        ChartKind::Pie { .. } => "pie",
    }
}

/// The data of a spec: categorical (`categories` + `series[].values`) or, for a scatter, `series[].points`.
fn data_of(spec: &Obj<'_>, scatter: bool) -> Outcome<Option<ChartData>> {
    let categories = spec.strings("categories", 0, MAX_POINTS)?;
    let Some(series) = spec.arr_len("series", 1, MAX_SERIES)? else {
        if categories.is_some() {
            return Err(Failure::new(format!("{} needs series to go with its categories.", spec.path())));
        }
        return Ok(None);
    };
    if scatter {
        if categories.is_some() {
            return Err(Failure::new(format!("{}: a scatter chart has points, not categories.", spec.path())));
        }
        let mut out = Vec::with_capacity(series.len());
        for (i, entry) in series.iter().enumerate() {
            let entry = Obj::at(entry, index_path(spec.path(), "series", i))?;
            entry.allow(&["name", "points"])?;
            let name = entry.text("name", 200, false)?.unwrap_or_default();
            let points = entry.arr_len("points", 1, MAX_POINTS)?.ok_or_else(|| {
                Failure::new(format!("{} is required for a scatter chart: [[x, y], …].", entry.path_of("points")))
            })?;
            let mut pairs = Vec::with_capacity(points.len());
            for (k, point) in points.iter().enumerate() {
                let pair = point.as_array().filter(|p| p.len() == 2).and_then(|p| {
                    Some([p[0].as_f64().filter(|v| v.is_finite())?, p[1].as_f64().filter(|v| v.is_finite())?])
                });
                pairs.push(pair.ok_or_else(|| {
                    Failure::new(format!("{}[{k}] must be [x, y] with two numbers.", entry.path_of("points")))
                })?);
            }
            out.push(PointSeries::new(name, pairs));
        }
        return Ok(Some(ChartData::Points(PointSet::new(out))));
    }
    let mut out = Vec::with_capacity(series.len());
    for (i, entry) in series.iter().enumerate() {
        let entry = Obj::at(entry, index_path(spec.path(), "series", i))?;
        entry.allow(&["name", "values"])?;
        let name = entry.text("name", 200, false)?.unwrap_or_default();
        let values = entry
            .arr_len("values", 1, MAX_POINTS)?
            .ok_or_else(|| Failure::new(format!("{} is required: one number (or null) per category.", entry.path_of("values"))))?;
        let mut numbers = Vec::with_capacity(values.len());
        for (k, value) in values.iter().enumerate() {
            numbers.push(match value {
                Value::Null => None,
                other => Some(other.as_f64().filter(|v| v.is_finite()).ok_or_else(|| {
                    Failure::new(format!("{}[{k}] must be a number or null.", entry.path_of("values")))
                })?),
            });
        }
        out.push(Series::with_gaps(name, numbers));
    }
    let categories: Vec<String> = categories.unwrap_or_default().into_iter().map(str::to_owned).collect();
    if let Some(longest) = out.iter().map(Series::len).max()
        && !categories.is_empty()
        && categories.len() < longest
    {
        return Err(Failure::new(format!(
            "{} has {} names, but a series has {longest} values. Give one category per value.",
            spec.path_of("categories"),
            categories.len()
        )));
    }
    Ok(Some(ChartData::Categorical(Dataset::new(categories, out))))
}

fn style_of(chart: &mut ChartSpec, spec: &Obj<'_>) -> Outcome<()> {
    if let Some(legend) = spec.choice("legend", LEGENDS)? {
        chart.style.legend = match legend {
            "bottom" => LegendPosition::Bottom,
            "left" => LegendPosition::Left,
            "right" => LegendPosition::Right,
            "none" => LegendPosition::None,
            _ => LegendPosition::Top,
        };
    }
    if let Some(labels) = spec.choice("value_labels", VALUE_LABELS)? {
        chart.style.labels = match labels {
            "endpoints" => LabelPolicy::Endpoints,
            "extremes" => LabelPolicy::Extremes,
            "all" => LabelPolicy::All,
            _ => LabelPolicy::None,
        };
    }
    if let Some(gridlines) = spec.bool("gridlines")? {
        chart.style.gridlines = gridlines;
    }
    Ok(())
}

/// A new chart. Without data it is the app's own sample (Q1–Q4, Actual and Target) so the item never draws empty.
pub fn build(spec: &Obj<'_>) -> Outcome<ChartSpec> {
    let name = spec.choice("chart", KINDS)?.unwrap_or("bar");
    let kind = kind_of(name);
    let data = match data_of(spec, name == "scatter")? {
        Some(data) => data,
        None if name == "scatter" => {
            return Err(Failure::new(format!(
                "{} is required for a scatter chart: [{{\"name\": \"…\", \"points\": [[x, y], …]}}].",
                spec.path_of("series")
            )));
        }
        None => ChartData::Categorical(Dataset::new(
            ["Q1", "Q2", "Q3", "Q4"],
            [Series::new("Actual", [12.0, 19.0, 15.0, 24.0]), Series::new("Target", [15.0, 15.0, 20.0, 20.0])],
        )),
    };
    let mut chart = ChartSpec::new(kind, data);
    style_of(&mut chart, spec)?;
    Ok(chart)
}

/// Applies an update's `chart` object: a new `chart` kind, new data (`categories` + `series`, replacing the old data
/// whole), and the style fields.
pub fn edit(chart: &mut ChartSpec, spec: &Obj<'_>) -> Outcome<()> {
    spec.allow(FIELDS)?;
    let name = spec.choice("chart", KINDS)?;
    let scatter = name.map_or(matches!(chart.kind, ChartKind::Scatter), |n| n == "scatter");
    if let Some(data) = data_of(spec, scatter)? {
        chart.data = data;
    }
    if let Some(name) = name {
        let categorical = matches!(chart.data, ChartData::Categorical(_));
        if scatter == categorical {
            return Err(Failure::new(format!(
                "{}: changing between a scatter chart and the other kinds needs new data in series.",
                spec.path()
            )));
        }
        chart.kind = kind_of(name);
    }
    style_of(chart, spec)
}

pub fn summary(chart: &ChartSpec) -> Value {
    let legend = match chart.style.legend {
        LegendPosition::None => "none",
        LegendPosition::Top => "top",
        LegendPosition::Bottom => "bottom",
        LegendPosition::Left => "left",
        LegendPosition::Right => "right",
    };
    let labels = match chart.style.labels {
        LabelPolicy::None => "none",
        LabelPolicy::Endpoints => "endpoints",
        LabelPolicy::Extremes => "extremes",
        LabelPolicy::All => "all",
    };
    let mut out = json!({ "chart": kind_name(&chart.kind) });
    match &chart.data {
        ChartData::Categorical(data) => {
            out["categories"] = json!(data.categories());
            out["series"] = data
                .series()
                .iter()
                .map(|s| json!({ "name": s.name, "values": s.values() }))
                .collect::<Vec<_>>()
                .into();
        }
        ChartData::Points(points) => {
            out["series"] = points
                .series()
                .iter()
                .map(|s| json!({ "name": s.name, "points": s.points() }))
                .collect::<Vec<_>>()
                .into();
        }
    }
    out["legend"] = legend.into();
    out["value_labels"] = labels.into();
    out["gridlines"] = chart.style.gridlines.into();
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_chart_is_built_edited_and_read() {
        let spec = json!({ "chart": "line", "categories": ["a", "b"], "series": [{ "name": "s", "values": [1, null] }], "legend": "none" });
        let mut chart = build(&Obj::at(&spec, "items[0]").unwrap()).unwrap();
        let read = summary(&decode(&encode(&chart)).unwrap());
        assert_eq!(read["chart"], "line");
        assert_eq!(read["series"][0]["values"], json!([1.0, null]));
        assert_eq!(read["legend"], "none");

        let change = json!({ "chart": "stacked_bar", "value_labels": "all" });
        edit(&mut chart, &Obj::at(&change, "items[0].chart").unwrap()).unwrap();
        assert_eq!(kind_name(&chart.kind), "stacked_bar");
        let to_scatter = json!({ "chart": "scatter" });
        assert!(edit(&mut chart, &Obj::at(&to_scatter, "c").unwrap()).is_err());
        let with_points = json!({ "chart": "scatter", "series": [{ "name": "p", "points": [[1, 2], [3, 4]] }] });
        edit(&mut chart, &Obj::at(&with_points, "c").unwrap()).unwrap();
        assert_eq!(summary(&chart)["series"][0]["points"], json!([[1.0, 2.0], [3.0, 4.0]]));
    }

    #[test]
    fn every_kind_reads_back_by_its_name() {
        for name in KINDS {
            assert_eq!(kind_name(&kind_of(name)), *name);
        }
    }

    #[test]
    fn too_few_categories_are_refused() {
        let spec = json!({ "categories": ["a"], "series": [{ "values": [1, 2] }] });
        assert!(build(&Obj::at(&spec, "i").unwrap()).is_err());
    }
}
