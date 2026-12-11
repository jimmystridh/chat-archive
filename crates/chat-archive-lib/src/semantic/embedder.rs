//! Turns text into unit-length vectors whose dot product measures how close
//! two texts are in meaning.

use std::path::Path;

use crate::error::{Error, Result};

pub trait Embedder: Send {
    /// Names the model; vectors from different models never mix.
    fn model_id(&self) -> &str;
    /// Similarity below which a Passage is unrelated to a query; models
    /// differ in how their scores spread.
    fn relevance_floor(&self) -> f32;
    fn embed_passages(&mut self, passages: &[String]) -> Result<Vec<Vec<f32>>>;
    fn embed_query(&mut self, query: &str) -> Result<Vec<f32>>;
}

pub(crate) fn normalize(mut vector: Vec<f32>) -> Vec<f32> {
    let norm = vector.iter().map(|value| value * value).sum::<f32>().sqrt();
    if norm > 0.0 {
        vector.iter_mut().for_each(|value| *value /= norm);
    }
    vector
}

/// multilingual-e5-small, run in-process with ONNX Runtime.
pub struct E5Embedder {
    session: ort::session::Session,
    tokenizer: tokenizers::Tokenizer,
    takes_token_types: bool,
}

impl E5Embedder {
    /// Passages per model call; similar lengths are batched together so
    /// little time goes on padding.
    pub const BATCH: usize = 16;
    const MAX_TOKENS: usize = 512;

    /// Loads the model to run on `threads` cores.
    pub fn load(dir: &Path, threads: usize) -> Result<Self> {
        use ort::ep::CPU;
        use ort::session::Session;
        use tokenizers::{PaddingParams, PaddingStrategy, Tokenizer, TruncationParams};

        let mut tokenizer =
            Tokenizer::from_file(dir.join("tokenizer.json")).map_err(semantic_error)?;
        tokenizer
            .with_truncation(Some(TruncationParams {
                max_length: Self::MAX_TOKENS,
                ..Default::default()
            }))
            .map_err(semantic_error)?;
        tokenizer.with_padding(Some(PaddingParams {
            strategy: PaddingStrategy::BatchLongest,
            pad_id: 1,
            pad_token: "<pad>".into(),
            ..Default::default()
        }));
        // Without the arena and memory patterns, memory stays flat across the
        // many input shapes an archive produces instead of growing with each.
        let session = Session::builder(environment()?)
            .map_err(semantic_error)?
            .with_execution_providers([CPU::default().with_arena_allocator(false).build()])
            .map_err(semantic_error)?
            .with_memory_pattern(false)
            .map_err(semantic_error)?
            .with_intra_threads(threads.max(1))
            .map_err(semantic_error)?
            .commit_from_file(dir.join("model_quantized.onnx"))
            .map_err(semantic_error)?;
        let takes_token_types = session
            .inputs()
            .iter()
            .any(|input| input.name() == "token_type_ids");
        Ok(Self {
            session,
            tokenizer,
            takes_token_types,
        })
    }

    fn embed(&mut self, texts: Vec<String>) -> Result<Vec<Vec<f32>>> {
        let mut order: Vec<usize> = (0..texts.len()).collect();
        order.sort_by_key(|at| texts[*at].len());
        let mut vectors = vec![Vec::new(); texts.len()];
        for batch in order.chunks(Self::BATCH) {
            let inputs: Vec<&str> = batch.iter().map(|at| texts[*at].as_str()).collect();
            for (at, vector) in batch.iter().zip(self.embed_batch(inputs)?) {
                vectors[*at] = vector;
            }
        }
        Ok(vectors)
    }

    fn embed_batch(&mut self, texts: Vec<&str>) -> Result<Vec<Vec<f32>>> {
        use ort::value::Tensor;

        let encodings = self
            .tokenizer
            .encode_batch(texts, true)
            .map_err(semantic_error)?;
        let rows = encodings.len();
        let tokens = encodings.first().map_or(0, |encoding| encoding.len());
        if rows == 0 || tokens == 0 {
            return Ok(vec![Vec::new(); rows]);
        }
        let ids: Vec<i64> = encodings
            .iter()
            .flat_map(|encoding| encoding.get_ids().iter().map(|id| *id as i64))
            .collect();
        let mask: Vec<i64> = encodings
            .iter()
            .flat_map(|encoding| encoding.get_attention_mask().iter().map(|m| *m as i64))
            .collect();
        let shape = [rows as i64, tokens as i64];
        let mut inputs = ort::inputs![
            "input_ids" => Tensor::from_array((shape, ids)).map_err(semantic_error)?,
            "attention_mask" => Tensor::from_array((shape, mask.clone())).map_err(semantic_error)?,
        ];
        if self.takes_token_types {
            inputs.push((
                "token_type_ids".into(),
                Tensor::from_array((shape, vec![0_i64; rows * tokens]))
                    .map_err(semantic_error)?
                    .into(),
            ));
        }
        let outputs = self.session.run(inputs).map_err(semantic_error)?;
        let (hidden_shape, hidden) = outputs[0]
            .try_extract_tensor::<f32>()
            .map_err(semantic_error)?;
        let dimensions = hidden_shape[2] as usize;
        Ok((0..rows)
            .map(|row| {
                let mut sum = vec![0.0; dimensions];
                let mut count: f32 = 0.0;
                for token in 0..tokens {
                    if mask[row * tokens + token] == 0 {
                        continue;
                    }
                    count += 1.0;
                    let start = (row * tokens + token) * dimensions;
                    for (total, value) in sum.iter_mut().zip(&hidden[start..start + dimensions]) {
                        *total += value;
                    }
                }
                normalize(
                    sum.into_iter()
                        .map(|total| total / count.max(1.0))
                        .collect(),
                )
            })
            .collect())
    }
}

/// ONNX Runtime allows one environment per process; every model shares it.
fn environment() -> Result<&'static ort::environment::Environment> {
    static ENVIRONMENT: std::sync::OnceLock<ort::environment::Environment> =
        std::sync::OnceLock::new();
    if let Some(environment) = ENVIRONMENT.get() {
        return Ok(environment);
    }
    let environment = ort::init()
        .with_name("chat-archive")
        .build()
        .map_err(semantic_error)?;
    Ok(ENVIRONMENT.get_or_init(|| environment))
}

fn semantic_error(error: impl std::fmt::Display) -> Error {
    Error::Semantic(error.to_string())
}

impl Embedder for E5Embedder {
    fn model_id(&self) -> &str {
        super::model::MODEL_ID
    }

    /// E5 scores unrelated text around 0.75 and related text above 0.82.
    fn relevance_floor(&self) -> f32 {
        0.8
    }

    fn embed_passages(&mut self, passages: &[String]) -> Result<Vec<Vec<f32>>> {
        self.embed(
            passages
                .iter()
                .map(|passage| format!("passage: {passage}"))
                .collect(),
        )
    }

    fn embed_query(&mut self, query: &str) -> Result<Vec<f32>> {
        Ok(self
            .embed(vec![format!("query: {query}")])?
            .pop()
            .unwrap_or_default())
    }
}

/// A stand-in model for tests and demo data: hashes lowercase words into
/// buckets, so texts sharing words score as similar. Never downloads.
#[derive(Debug, Clone, Default)]
pub struct WordHashEmbedder;

impl WordHashEmbedder {
    pub const MODEL_ID: &str = "word-hash";
    const DIMENSIONS: usize = 64;

    fn vector(text: &str) -> Vec<f32> {
        use std::hash::{Hash, Hasher};

        let mut vector = vec![0.0; Self::DIMENSIONS];
        for word in text
            .split(|ch: char| !ch.is_alphanumeric())
            .filter(|word| word.chars().count() > 2)
        {
            let mut hasher = std::collections::hash_map::DefaultHasher::new();
            word.to_lowercase().hash(&mut hasher);
            vector[(hasher.finish() % Self::DIMENSIONS as u64) as usize] += 1.0;
        }
        normalize(vector)
    }
}

impl Embedder for WordHashEmbedder {
    fn model_id(&self) -> &str {
        Self::MODEL_ID
    }

    fn relevance_floor(&self) -> f32 {
        0.1
    }

    fn embed_passages(&mut self, passages: &[String]) -> Result<Vec<Vec<f32>>> {
        Ok(passages
            .iter()
            .map(|passage| Self::vector(passage))
            .collect())
    }

    fn embed_query(&mut self, query: &str) -> Result<Vec<f32>> {
        Ok(Self::vector(query))
    }
}
