//! Domain model. Deliberately mirrors the *behaviour* verified in Phase 0 while
//! removing the parts that were structural limitations (base64 audio in the
//! project document, blob URLs, per-folder duplicated track lists).

pub mod cue;
pub mod instance;
pub mod midi_capture;
pub mod project;
pub mod timeline;

pub use cue::{Cue, CueArgs, CueId, CueMode, LengthSource, Protocol, OscArg};
pub use instance::{is_audio_lane, is_cue_lane, CueInstance, EnvPoint, InstanceId};
pub use midi_capture::{MidiCapture, MidiConfig, MidiControlKey, MidiControlKind, MidiLane};
pub use project::{MediaRef, Project, SCHEMA_VERSION};
pub use timeline::{Clip, ClipId, Folder, FolderId, Track, TrackId, TrackKind};
