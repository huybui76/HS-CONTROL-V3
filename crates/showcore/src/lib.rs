//! showcore — the OS-agnostic engine for the show-control application.
//!
//! Layer contract:
//!   * nothing in this crate may depend on a UI toolkit, a windowing system,
//!     or a platform API;
//!   * time is owned exclusively by [`clock`]; every other subsystem *reads* it;
//!   * all external output passes through [`router`] so SAFE/LIVE is enforced
//!     in exactly one place.

pub mod anchor_audit;
pub mod audio;
pub mod audio_follow;
pub mod clock;
pub mod cue_list;
pub mod edit;
pub mod engine;
pub mod chase;
pub mod clip_state;
pub mod ltc;
pub mod ltc_input;
pub mod ltc_capture;
pub mod media;
pub mod osc_in;
pub mod osc_map;
pub mod history;
pub mod integrity;
pub mod learn;
pub mod midi;
pub mod midi_in;
pub mod midi_record;
pub mod record;
pub mod recovery;
pub mod resolume_map;
pub mod resolume_shortcuts;
pub mod model;
pub mod persist;
pub mod press_classify;
pub mod router;
pub mod scheduler;
pub mod time;

pub use clock::{ShowClock, TransportState};
pub use engine::{Emission, EmissionKind, PlaybackEngine, Sink};
pub use model::{Cue, CueMode, Project};
pub use router::{OutputMode, OutputRouter};
pub use scheduler::{CueScheduler, SchedAction};
pub use history::History;
pub use persist::{load_package, save_package};
pub use time::{FramePos, Rate, Timecode};
