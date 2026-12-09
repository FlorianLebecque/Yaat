//! The `"agent"` settings: what a new agent starts in, where agents open,
//! the models the picker lists, sounds and notifications.

use serde::{Deserialize, Serialize};

use super::{EFFORTS, MODES};

/// `"agent"` settings.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct AgentSettings {
    /// The permission mode a new agent starts in: `"default"` (ask),
    /// `"auto"` or `"plan"`; any other value is ignored. Unset: Claude Code's own default.
    pub permission_mode: Option<String>,
    /// The thinking effort a new agent starts at: `"low"`, `"medium"`,
    /// `"high"`, `"xhigh"` or `"max"`. Unset: Claude Code's own `effortLevel`.
    pub effort: Option<String>,
    /// Where new and reopened agents open: `"right_dock"`, or `"split"`
    /// (a pane split off the editor area, shared by later agents).
    pub open_in: OpenIn,
    /// The models the agent tab's picker lists, by id (`opus`,
    /// `opencode/big-pickle`). Empty: Claude's current models (its aliases)
    /// and every OpenCode model.
    pub models: Vec<String>,
    /// How loud an agent's pop plays (finished, needs you), 0 to 1; 0: no
    /// sound. Unset: 0.6.
    pub sound_volume: Option<f32>,
    /// A desktop notification when an agent finishes or needs you while no
    /// Yaat window has the focus.
    pub notifications: bool,
}

impl Default for AgentSettings {
    fn default() -> Self {
        Self {
            permission_mode: None,
            effort: None,
            open_in: OpenIn::default(),
            models: Vec::new(),
            sound_volume: None,
            notifications: true,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OpenIn {
    #[default]
    RightDock,
    Split,
}

impl yaat_core::settings::Settings for AgentSettings {
    const NAMESPACE: &'static str = "agent";
    const FIELDS: &'static [yaat_core::settings::Field] = {
        use yaat_core::settings::{Field, Kind};
        &[
            Field {
                key: "permission_mode",
                title: "Permission mode",
                help: "What a new agent starts in. Unset: Claude Code's own default.",
                kind: Kind::Choice(&MODES),
            },
            Field {
                key: "effort",
                title: "Thinking effort",
                help: "How hard a new agent thinks; higher spends more of the plan. Unset: Claude Code's effortLevel.",
                kind: Kind::Choice(&EFFORTS),
            },
            Field {
                key: "models",
                title: "Models in the picker",
                help: "Model ids the agent's model picker lists, e.g. opus, sonnet, opencode/big-pickle. Empty: Claude's current models and every OpenCode model.",
                kind: Kind::List,
            },
            Field {
                key: "open_in",
                title: "Open agents in",
                help: "New and reopened agents open in the right dock, or a split shared by later agents.",
                kind: Kind::Choice(&["right_dock", "split"]),
            },
            Field {
                key: "sound_volume",
                title: "Sound volume",
                help: "An agent pops when it finishes and when it needs you, each agent at its own pitch. 0: no sound.",
                kind: Kind::Number { min: 0., max: 1., step: 0.1, from: SOUND_VOLUME as f64 },
            },
            Field {
                key: "notifications",
                title: "Desktop notifications",
                help: "When an agent finishes or needs you while Yaat is in the background.",
                kind: Kind::Toggle,
            },
        ]
    };
}

/// `sound_volume` when unset.
pub(super) const SOUND_VOLUME: f32 = 0.6;
