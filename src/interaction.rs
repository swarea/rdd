use crate::sample::{Dimension, Draw};
use crate::terminal::{Dial, Exhibit, Fall, Strip};
use crate::wheel;

const DIMENSIONS: [Dimension; 4] = [
    Dimension::Agent,
    Dimension::Model,
    Dimension::Effort,
    Dimension::Strategy,
];

pub fn retained(mask: u8) -> Vec<Dimension> {
    DIMENSIONS
        .into_iter()
        .filter(|dimension| mask & (1 << dimension.key()) != 0)
        .collect()
}

pub fn startup(draw: &Draw<'_>, mask: u8, strategy_wheel: bool) -> Exhibit {
    let held = retained(mask);
    let mut dimensions = Vec::new();
    let mut exhibit = Exhibit::default();
    for selection in draw.selections() {
        let dimension = selection.dimension;
        let is_held = held
            .iter()
            .any(|&keep| keep == dimension || keep.depends_on(dimension));
        let labels = selection
            .labels
            .into_iter()
            .map(str::to_owned)
            .collect::<Vec<_>>();
        if !selection.fall.is_empty() {
            // The ball's recorded path is what decided this dimension.
            let mut fall = Fall::ordered(
                dimension.title(),
                Some(dimension.key()),
                is_held,
                labels,
                selection.fall,
            );
            fall.condition = draw.effort_condition();
            exhibit.board = Some(fall);
        } else if dimension == Dimension::Strategy && strategy_wheel {
            exhibit.dial = Some(Dial {
                title: "STRATEGY",
                key: Some(dimension.key()),
                held: is_held,
                weights: vec![1; labels.len()],
                labels,
                selected: selection.selected,
            });
        } else {
            exhibit.strips.push(Strip {
                key: dimension.key(),
                title: dimension.title(),
                held: is_held,
                follows: dimensions
                    .iter()
                    .rposition(|&prior| dimension.depends_on(prior)),
                labels,
                selected: selection.selected,
            });
            dimensions.push(dimension);
        }
    }
    exhibit
}

pub fn recovery(draw: &wheel::Draw<'_>) -> Exhibit {
    let sectors = draw.wheel.sectors();
    Exhibit {
        gate: None,
        lead: None,
        strips: Vec::new(),
        card: None,
        dice: None,
        board: None,
        pool: None,
        dial: Some(Dial {
            title: if draw.guidance().is_some() {
                "RECOVERY"
            } else {
                "CHOICE"
            },
            key: None,
            held: false,
            selected: draw.selected,
            labels: sectors.iter().map(|sector| sector.label.clone()).collect(),
            weights: sectors.iter().map(|sector| sector.weight).collect(),
        }),
        walk: None,
    }
}
