//! Example: RSS feed aggregation and keyword ranking pipeline.
//!
//! Demonstrates a complete pipeline that:
//! 1. Sources candidates from two "feeds" (mocked)
//! 2. Hydrates with word count
//! 3. Filters by minimum word count
//! 4. Scores by keyword relevance
//! 5. Selects top results by score
//!
//! Run with: `cargo run --example rss_ranker`

use std::ops::Add;

use comp_cat_rs::effect::io::Io;
use x_pipe_rs::filter::Filter;
use x_pipe_rs::hydrator::Hydrator;
use x_pipe_rs::pipeline::Pipeline;
use x_pipe_rs::score::Score;
use x_pipe_rs::scorer::Scorer;
use x_pipe_rs::selector::{Budget, MaxItems, TopNSelector};
use x_pipe_rs::side_effect::SideEffect;
use x_pipe_rs::source::Source;

// ── Domain types ──────────────────────────────────────────

/// A raw feed item before hydration.
#[derive(Clone)]
struct FeedItem {
    title: String,
    body: String,
    feed_name: String,
}

/// A hydrated feed item with computed metadata.
#[allow(dead_code)]
struct HydratedItem {
    title: String,
    body: String,
    feed_name: String,
    word_count: usize,
}

/// Query specifying which keywords to rank by.
#[derive(Clone)]
struct RssQuery {
    keywords: Vec<String>,
    min_words: usize,
}

// ── Source ─────────────────────────────────────────────────

struct RustBlogSource;

impl Source<RssQuery, FeedItem, std::convert::Infallible> for RustBlogSource {
    fn candidates(&self, _query: &RssQuery) -> Io<std::convert::Infallible, Vec<FeedItem>> {
        Io::pure(vec![
            FeedItem {
                title: "Async Rust in 2026".into(),
                body: "The async ecosystem has matured significantly with new runtime options".into(),
                feed_name: "Rust Blog".into(),
            },
            FeedItem {
                title: "Category Theory for Programmers".into(),
                body: "Functors and monads provide composable abstractions for effectful programs".into(),
                feed_name: "Rust Blog".into(),
            },
        ])
    }
}

struct HackerNewsSource;

impl Source<RssQuery, FeedItem, std::convert::Infallible> for HackerNewsSource {
    fn candidates(&self, _query: &RssQuery) -> Io<std::convert::Infallible, Vec<FeedItem>> {
        Io::pure(vec![
            FeedItem {
                title: "Why Rust is Taking Over Systems Programming".into(),
                body: "Rust ownership model eliminates data races at compile time".into(),
                feed_name: "Hacker News".into(),
            },
            FeedItem {
                title: "Short post".into(),
                body: "Hi".into(),
                feed_name: "Hacker News".into(),
            },
            FeedItem {
                title: "Functional Programming Patterns in Rust".into(),
                body: "Rust supports algebraic data types and pattern matching for functional style".into(),
                feed_name: "Hacker News".into(),
            },
        ])
    }
}

// ── Hydrator ──────────────────────────────────────────────

struct WordCountHydrator;

impl Hydrator<FeedItem, HydratedItem, std::convert::Infallible> for WordCountHydrator {
    fn hydrate(&self, item: FeedItem) -> Io<std::convert::Infallible, HydratedItem> {
        let word_count = item.body.split_whitespace().count();
        Io::pure(HydratedItem {
            title: item.title,
            body: item.body,
            feed_name: item.feed_name,
            word_count,
        })
    }
}

// ── Filter ────────────────────────────────────────────────

struct MinWordCountFilter {
    min_words: usize,
}

impl Filter<HydratedItem, std::convert::Infallible> for MinWordCountFilter {
    fn keep(&self, item: &HydratedItem) -> Io<std::convert::Infallible, bool> {
        Io::pure(item.word_count >= self.min_words)
    }
}

// ── Scorer ────────────────────────────────────────────────

struct KeywordScorer {
    keywords: Vec<String>,
}

impl Scorer<HydratedItem, std::convert::Infallible> for KeywordScorer {
    fn score(&self, item: &HydratedItem) -> Io<std::convert::Infallible, Score> {
        let text = format!("{} {}", item.title, item.body).to_lowercase();
        let keyword_hits = self
            .keywords
            .iter()
            .filter(|kw| text.contains(&kw.to_lowercase()))
            .fold(0.0_f64, |acc, _| acc + 1.0);
        // Boost by word count (longer articles get slight preference)
        #[allow(clippy::cast_precision_loss)] // Word counts are small; precision loss is acceptable.
        let word_count_f64 = item.word_count as f64;
        let length_bonus = word_count_f64.ln().max(0.0);
        let total = keyword_hits.add(length_bonus);
        Io::pure(Score::new(total).unwrap_or(Score::zero()))
    }
}

// ── Side Effect ───────────────────────────────────────────

struct LoggingEffect;

impl SideEffect<HydratedItem, std::convert::Infallible> for LoggingEffect {
    fn observe(&self, items: &[HydratedItem]) -> Io<std::convert::Infallible, ()> {
        let count = items.len();
        Io::suspend(move || {
            eprintln!("[pipeline] {count} candidates after filtering");
            Ok(())
        })
    }
}

// ── Main ──────────────────────────────────────────────────

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let query = RssQuery {
        keywords: vec!["rust".into(), "functional".into(), "category".into()],
        min_words: 5,
    };

    // Combine two sources into one stage
    let combined_source = CombinedSource;

    let pipeline = Pipeline::from_source(combined_source)
        .hydrate(WordCountHydrator)
        .filter(MinWordCountFilter {
            min_words: query.min_words,
        })
        .tap(LoggingEffect)
        .score(KeywordScorer {
            keywords: query.keywords.clone(),
        })
        .select(TopNSelector, Budget::new(MaxItems::new(3)));

    let results = pipeline.execute(query).run().map_err(|e| match e {})?;

    results.iter().enumerate().for_each(|(i, sc)| {
        eprintln!(
            "{}. [score={:.2}] {}",
            i + 1,
            sc.score().value(),
            sc.item().title,
        );
    });

    Ok(())
}

/// A source that combines both feeds sequentially.
struct CombinedSource;

impl Source<RssQuery, FeedItem, std::convert::Infallible> for CombinedSource {
    fn candidates(&self, query: &RssQuery) -> Io<std::convert::Infallible, Vec<FeedItem>> {
        let io1 = RustBlogSource.candidates(query);
        let io2 = HackerNewsSource.candidates(query);
        io1.zip(io2)
            .map(|(a, b)| a.into_iter().chain(b).collect())
    }
}
