//! Integration tests: end-to-end pipeline execution.

#![allow(clippy::float_cmp)] // All test scores derive from small integers; exact comparison is safe.

use comp_cat_rs::effect::io::Io;
use x_pipe_rs::filter::Filter;
use x_pipe_rs::hydrator::Hydrator;
use x_pipe_rs::pipeline::Pipeline;
use x_pipe_rs::score::Score;
use x_pipe_rs::scorer::Scorer;
use x_pipe_rs::selector::{Budget, MaxItems, TopNSelector};
use x_pipe_rs::side_effect::SideEffect;
use x_pipe_rs::source::Source;

// ── Test domain types ─────────────────────────────────────

#[derive(Clone, Debug, PartialEq)]
struct Item {
    name: String,
    value: i32,
}

#[derive(Clone)]
struct Query {
    _min_value: i32,
}

// ── Implementations ───────────────────────────────────────

struct FixedSource {
    items: Vec<Item>,
}

impl Source<Query, Item, std::convert::Infallible> for FixedSource {
    fn candidates(&self, _q: &Query) -> Io<std::convert::Infallible, Vec<Item>> {
        Io::pure(self.items.clone())
    }
}

struct IdentityHydrator;

impl Hydrator<Item, Item, std::convert::Infallible> for IdentityHydrator {
    fn hydrate(&self, item: Item) -> Io<std::convert::Infallible, Item> {
        Io::pure(item)
    }
}

struct MinValueFilter;

impl Filter<Item, std::convert::Infallible> for MinValueFilter {
    fn keep(&self, item: &Item) -> Io<std::convert::Infallible, bool> {
        // Uses the query's min_value via closure; for simplicity,
        // we hardcode a threshold here.
        Io::pure(item.value >= 2)
    }
}

struct ValueScorer;

impl Scorer<Item, std::convert::Infallible> for ValueScorer {
    fn score(&self, item: &Item) -> Io<std::convert::Infallible, Score> {
        Io::pure(Score::new(f64::from(item.value)).unwrap_or(Score::zero()))
    }
}

struct CountEffect {
    label: String,
}

impl SideEffect<Item, std::convert::Infallible> for CountEffect {
    fn observe(&self, items: &[Item]) -> Io<std::convert::Infallible, ()> {
        let label = self.label.clone();
        let count = items.len();
        Io::suspend(move || {
            eprintln!("[{label}] {count} items");
            Ok(())
        })
    }
}

// ── Tests ─────────────────────────────────────────────────

#[test]
fn full_pipeline_produces_ranked_results() -> Result<(), Box<dyn std::error::Error>> {
    let source = FixedSource {
        items: vec![
            Item { name: "a".into(), value: 1 },
            Item { name: "b".into(), value: 5 },
            Item { name: "c".into(), value: 3 },
            Item { name: "d".into(), value: 2 },
            Item { name: "e".into(), value: 4 },
        ],
    };

    let pipeline = Pipeline::from_source(source)
        .hydrate(IdentityHydrator)
        .filter(MinValueFilter)
        .tap(CountEffect { label: "post-filter".into() })
        .score(ValueScorer)
        .select(TopNSelector, Budget::new(MaxItems::new(3)));

    let query = Query { _min_value: 2 };
    let results = pipeline.execute(query).run().map_err(|e| match e {})?;

    // Should have 3 results (budget = 3, 4 items pass filter)
    assert_eq!(results.len(), 3);

    // Should be sorted by score descending
    assert_eq!(results[0].item().name, "b"); // value=5
    assert_eq!(results[1].item().name, "e"); // value=4
    assert_eq!(results[2].item().name, "c"); // value=3

    // Scores should match values
    assert_eq!(results[0].score().value(), 5.0);
    assert_eq!(results[1].score().value(), 4.0);
    assert_eq!(results[2].score().value(), 3.0);

    Ok(())
}

#[test]
fn pipeline_with_no_candidates_produces_empty() -> Result<(), Box<dyn std::error::Error>> {
    let source = FixedSource { items: Vec::new() };

    let pipeline = Pipeline::from_source(source)
        .score(ValueScorer)
        .select(TopNSelector, Budget::new(MaxItems::new(10)));

    let query = Query { _min_value: 0 };
    let results = pipeline.execute(query).run().map_err(|e| match e {})?;

    assert!(results.is_empty());
    Ok(())
}

#[test]
fn filter_removes_all_candidates() -> Result<(), Box<dyn std::error::Error>> {
    let source = FixedSource {
        items: vec![
            Item { name: "low".into(), value: 0 },
            Item { name: "also low".into(), value: 1 },
        ],
    };

    let pipeline = Pipeline::from_source(source)
        .filter(MinValueFilter) // keeps value >= 2
        .score(ValueScorer)
        .select(TopNSelector, Budget::new(MaxItems::new(10)));

    let query = Query { _min_value: 0 };
    let results = pipeline.execute(query).run().map_err(|e| match e {})?;

    assert!(results.is_empty());
    Ok(())
}

#[test]
fn combined_scorers_add_scores() -> Result<(), Box<dyn std::error::Error>> {
    use x_pipe_rs::scorer::CombinedScorer;

    struct ConstScorer {
        value: f64,
    }

    impl Scorer<Item, std::convert::Infallible> for ConstScorer {
        fn score(&self, _item: &Item) -> Io<std::convert::Infallible, Score> {
            Io::pure(Score::new(self.value).unwrap_or(Score::zero()))
        }
    }

    let source = FixedSource {
        items: vec![Item { name: "x".into(), value: 1 }],
    };

    let combined = CombinedScorer::new(
        ConstScorer { value: 3.0 },
        ConstScorer { value: 7.0 },
    );

    let pipeline = Pipeline::from_source(source)
        .score(combined)
        .select(TopNSelector, Budget::new(MaxItems::new(1)));

    let query = Query { _min_value: 0 };
    let results = pipeline.execute(query).run().map_err(|e| match e {})?;

    assert_eq!(results.len(), 1);
    assert_eq!(results[0].score().value(), 10.0); // 3.0 + 7.0

    Ok(())
}

#[test]
fn hydrator_transforms_item_type() -> Result<(), Box<dyn std::error::Error>> {
    #[derive(Clone)]
    struct RichItem {
        _name: String,
        doubled_value: i32,
    }

    struct DoublingHydrator;

    impl Hydrator<Item, RichItem, std::convert::Infallible> for DoublingHydrator {
        fn hydrate(&self, item: Item) -> Io<std::convert::Infallible, RichItem> {
            Io::pure(RichItem {
                _name: item.name,
                doubled_value: item.value * 2,
            })
        }
    }

    struct RichScorer;

    impl Scorer<RichItem, std::convert::Infallible> for RichScorer {
        fn score(&self, item: &RichItem) -> Io<std::convert::Infallible, Score> {
            Io::pure(Score::new(f64::from(item.doubled_value)).unwrap_or(Score::zero()))
        }
    }

    let source = FixedSource {
        items: vec![
            Item { name: "a".into(), value: 2 },
            Item { name: "b".into(), value: 5 },
        ],
    };

    let pipeline = Pipeline::from_source(source)
        .hydrate(DoublingHydrator)
        .score(RichScorer)
        .select(TopNSelector, Budget::new(MaxItems::new(2)));

    let query = Query { _min_value: 0 };
    let results = pipeline.execute(query).run().map_err(|e| match e {})?;

    assert_eq!(results.len(), 2);
    assert_eq!(results[0].score().value(), 10.0); // 5 * 2
    assert_eq!(results[1].score().value(), 4.0);  // 2 * 2

    Ok(())
}
