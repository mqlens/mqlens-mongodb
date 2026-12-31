//! Aggregation pipelines.

use crate::connect::{first_of, page_of, refusal_of, Connection, Page, READ_TIMEOUT};
use crate::query_text::parse_list;
use futures::TryStreamExt as _;
use mongodb::bson::{doc, Bson, Document};
use mongodb::options::AggregateOptions;
use std::time::Duration;

/// How many results a run shows.
const MOST: usize = 1000;
/// How many documents a look at a stage shows.
const SAMPLE: usize = 20;

#[derive(Clone, Debug, PartialEq)]
pub struct Pipeline(pub(crate) Vec<Document>);

/// Where a pipeline writes, as far as it can be told.
#[derive(Clone, Debug, PartialEq)]
pub struct Target {
    /// Unless it is the one the pipeline runs in.
    pub database: Option<String>,
    pub collection: Option<String>,
}

impl Pipeline {
    /// Reads a list of stages.
    pub fn read(text: &str) -> Result<Self, String> {
        let stages = parse_list(text)?.into_iter().enumerate().map(|(ix, stage)| match stage {
            Bson::Document(stage) if stage.len() == 1 => Ok(stage),
            other => {
                let must = if other.as_document().is_some() { "have one operator" } else { "be an object" };
                Err(format!("Stage {} must {must}, as in {{ $match: {{ field: 1 }} }}.", ix + 1))
            }
        });
        Ok(Self(stages.collect::<Result<_, _>>()?))
    }

    /// The operator of each stage.
    pub fn stages(&self) -> Vec<&str> {
        self.0.iter().flat_map(Document::keys).map(String::as_str).collect()
    }

    /// Where it writes, if it does.
    pub fn writes(&self) -> Option<Target> {
        let to = self.0.iter().find_map(|stage| stage.get("$out").or_else(|| stage.get("$merge")))?;
        let to = to.as_document().and_then(|to| to.get("into")).unwrap_or(to);
        let part = |name| to.as_document().and_then(|to| to.get_str(name).ok());
        let named = |name: Option<&str>| name.filter(|name| !name.is_empty()).map(str::to_string);
        Some(Target { database: named(part("db")), collection: named(to.as_str().or_else(|| part("coll"))) })
    }
}

impl Connection {
    /// Runs `pipeline` and gives its first results, or none when it writes.
    pub async fn aggregate(
        &self,
        database: &str,
        collection: &str,
        pipeline: &Pipeline,
        confirmed: bool,
    ) -> Result<Page, String> {
        if pipeline.writes().is_none() {
            return self.first(database, collection, pipeline.0.clone(), MOST, None).await;
        }
        self.may_at_once(confirmed)?;
        if let Some(shared) = self.shared() {
            let mut done = shared.aggregate(database, collection, pipeline.0.clone()).await?;
            while done.try_next().await?.is_some() {}
            return Ok(Page::new(Vec::new(), false));
        }
        let from = self.writable(database, collection)?;
        from.aggregate(pipeline.0.clone()).await.map_err(|e| refusal_of("run", "the pipeline", e))?;
        Ok(Page::new(Vec::new(), false))
    }

    /// Some documents as they are after the first `count` stages.
    pub async fn preview(
        &self,
        database: &str,
        collection: &str,
        pipeline: &Pipeline,
        count: usize,
    ) -> Result<Page, String> {
        let part = Pipeline(pipeline.0.iter().take(count).cloned().collect());
        if part.writes().is_some() {
            return Err("This stage writes, so it has no preview.".into());
        }
        self.first(database, collection, part.0, SAMPLE, Some(READ_TIMEOUT)).await
    }

    async fn first(
        &self,
        database: &str,
        collection: &str,
        mut stages: Vec<Document>,
        size: usize,
        limit: Option<Duration>,
    ) -> Result<Page, String> {
        // One more tells whether there are others.
        stages.push(doc! { "$limit": size as i64 + 1 });
        if let Some(shared) = self.shared() {
            return page_of(shared.aggregate(database, collection, stages).await?, size).await;
        }
        let collection = self.client()?.database(database).collection::<Document>(collection);
        let failed = |e| refusal_of("run", "the pipeline", e);
        let options = AggregateOptions::builder().max_time(limit).build();
        let found = collection.aggregate(stages).with_options(options).with_type().await.map_err(failed)?;
        first_of(found, size, failed).await
    }
}
