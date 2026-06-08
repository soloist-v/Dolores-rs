//! OCR model inference primitives.
//!
//! This crate deliberately stays small: it loads bundled or caller-provided
//! ONNX models and exposes direct inference entry points. Image preprocessing,
//! text decoding, UI querying, and screen matching belong in higher layers.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use ndarray::ArrayView4;
use ort::{
    ep,
    session::{Session, builder::GraphOptimizationLevel},
    value::{TensorRef, ValueType},
};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OcrModelPaths {
    pub detection: PathBuf,
    pub recognition: PathBuf,
}

impl OcrModelPaths {
    pub fn from_dir(model_dir: impl AsRef<Path>) -> Self {
        let model_dir = model_dir.as_ref();
        Self {
            detection: model_dir.join("det.onnx"),
            recognition: model_dir.join("rec.onnx"),
        }
    }

    pub fn bundled() -> Result<Self> {
        let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
        let paths = Self::from_dir(manifest_dir.join("models"));
        paths.validate()?;
        Ok(paths)
    }

    pub fn validate(&self) -> Result<()> {
        ensure_model_file(&self.detection, "detection")?;
        ensure_model_file(&self.recognition, "recognition")?;
        Ok(())
    }
}

#[derive(Debug)]
pub struct OcrEngine {
    paths: OcrModelPaths,
    detection: Session,
    recognition: Session,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModelIo {
    pub name: String,
    pub dtype: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModelSummary {
    pub name: String,
    pub inputs: Vec<ModelIo>,
    pub outputs: Vec<ModelIo>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TensorSummary {
    pub name: String,
    pub dtype: String,
    pub shape: Vec<usize>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SmokeInferenceReport {
    pub detection_outputs: Vec<TensorSummary>,
    pub recognition_outputs: Vec<TensorSummary>,
}

impl OcrEngine {
    pub fn new(paths: OcrModelPaths) -> Result<Self> {
        paths.validate()?;
        let _ = ort::init().commit();
        Ok(Self {
            detection: load_session(&paths.detection)
                .with_context(|| format!("failed to load {}", paths.detection.display()))?,
            recognition: load_session(&paths.recognition)
                .with_context(|| format!("failed to load {}", paths.recognition.display()))?,
            paths,
        })
    }

    pub fn bundled() -> Result<Self> {
        Self::new(OcrModelPaths::bundled()?)
    }

    pub fn paths(&self) -> &OcrModelPaths {
        &self.paths
    }

    pub fn model_summaries(&self) -> Vec<ModelSummary> {
        vec![
            summarize_session("detection", &self.detection),
            summarize_session("recognition", &self.recognition),
        ]
    }

    pub fn infer_detection(&mut self, input: ArrayView4<'_, f32>) -> Result<Vec<TensorSummary>> {
        run_session(&mut self.detection, input).context("detection inference failed")
    }

    pub fn infer_recognition(&mut self, input: ArrayView4<'_, f32>) -> Result<Vec<TensorSummary>> {
        run_session(&mut self.recognition, input).context("recognition inference failed")
    }

    pub fn smoke_inference(&mut self) -> Result<SmokeInferenceReport> {
        let detection_input = ndarray::Array4::<f32>::zeros((1, 3, 640, 640));
        let recognition_input = ndarray::Array4::<f32>::zeros((1, 3, 48, 320));
        Ok(SmokeInferenceReport {
            detection_outputs: self.infer_detection(detection_input.view())?,
            recognition_outputs: self.infer_recognition(recognition_input.view())?,
        })
    }
}

fn run_session(session: &mut Session, input: ArrayView4<'_, f32>) -> Result<Vec<TensorSummary>> {
    let tensor = TensorRef::from_array_view(input).map_err(anyhow_from_display)?;
    let outputs = session
        .run(ort::inputs![tensor])
        .map_err(anyhow_from_display)?;
    outputs
        .iter()
        .map(|(name, value)| {
            let (shape, _data) = value
                .try_extract_tensor::<f32>()
                .map_err(anyhow_from_display)?;
            Ok(TensorSummary {
                name: name.to_string(),
                dtype: format!("{:?}", value.dtype()),
                shape: shape_to_vec(shape),
            })
        })
        .collect()
}

fn load_session(path: &Path) -> Result<Session> {
    let mut builder = Session::builder()
        .map_err(anyhow_from_display)?
        .with_optimization_level(GraphOptimizationLevel::Disable)
        .map_err(anyhow_from_display)?
        .with_memory_pattern(false)
        .map_err(anyhow_from_display)?
        .with_parallel_execution(false)
        .map_err(anyhow_from_display)?
        .with_intra_threads(1)
        .map_err(anyhow_from_display)?
        .with_inter_threads(1)
        .map_err(anyhow_from_display)?;

    if should_use_directml() {
        builder = builder
            .with_execution_providers([ep::DirectML::default().build()])
            .map_err(anyhow_from_display)?;
    }

    builder.commit_from_file(path).map_err(anyhow_from_display)
}

fn summarize_session(name: impl Into<String>, session: &Session) -> ModelSummary {
    ModelSummary {
        name: name.into(),
        inputs: session
            .inputs()
            .iter()
            .map(|input| summarize_io(input.name(), input.dtype()))
            .collect(),
        outputs: session
            .outputs()
            .iter()
            .map(|output| summarize_io(output.name(), output.dtype()))
            .collect(),
    }
}

fn summarize_io(name: &str, dtype: &ValueType) -> ModelIo {
    ModelIo {
        name: name.to_string(),
        dtype: format!("{dtype:?}"),
    }
}

fn shape_to_vec(shape: &[i64]) -> Vec<usize> {
    shape
        .iter()
        .map(|dim| usize::try_from(*dim).unwrap_or_default())
        .collect()
}

fn ensure_model_file(path: &Path, name: &str) -> Result<()> {
    if path.is_file() {
        Ok(())
    } else {
        anyhow::bail!("{name} model file does not exist: {}", path.display())
    }
}

fn anyhow_from_display(error: impl std::fmt::Display) -> anyhow::Error {
    anyhow::anyhow!("{error}")
}

fn should_use_directml() -> bool {
    if std::env::var_os("OCR_DISABLE_DML").is_some() {
        return false;
    }

    if let Some(path) = std::env::var_os("ORT_DYLIB_PATH").map(PathBuf::from) {
        return path
            .parent()
            .is_some_and(|parent| parent.join("DirectML.dll").is_file());
    }

    std::env::var_os("OCR_FORCE_DML").is_some()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bundled_model_paths_exist() {
        OcrModelPaths::bundled().unwrap();
    }

    #[test]
    fn bundled_models_run_zero_input_inference() {
        let mut engine = OcrEngine::bundled().unwrap();
        let report = engine.smoke_inference().unwrap();
        assert!(!report.detection_outputs.is_empty());
        assert!(!report.recognition_outputs.is_empty());
    }
}
