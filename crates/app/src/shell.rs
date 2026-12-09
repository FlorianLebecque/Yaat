//! The application's shell: the root view with its docks and panes and the
//! panel model it saves, the registry modules plug into, what a tab shows,
//! the settings files and their tab, the theme in use, and watching folders on disk.

pub mod appearance;
pub mod layout;
pub mod registry;
pub mod settings;
pub mod settings_view;
pub mod tab;
pub mod themes;
pub mod watch;
pub mod workspace;
