//! ps-media (batch 2C+): bounded media pipelines (photo metrics, later
//! audio/video metadata per doc §30/§31). Pure parking lot for bounded,
//! restartable feature passes; format bounds live next to each parser.
pub mod audio;
pub mod frames;
pub mod photo;
pub mod pipeline;
pub mod subtitle;
pub mod tools;
pub mod track;
pub mod video;
