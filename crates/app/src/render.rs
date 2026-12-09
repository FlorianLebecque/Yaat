//! Drawing shared by tabs: the Markdown renderer (preview tabs, agent
//! replies) and the Mermaid diagrams inside it, graph edges, the diagram
//! camera and drill-down zoom, and selecting rendered text.

pub mod graph_paint;
pub mod markdown;
pub mod mermaid;
pub mod text_select;
pub mod zoom;
