//! How this machine shows the thread list.
use crate::state::list::{Grouping, ProjectOrder, Section};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeSet, HashSet};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct SidebarPreferences {
    /// A folder for each project in place of one list.
    pub by_project: bool,
    /// Working threads have their own section.
    pub working_section: bool,
    pub grouping: Grouping,
    pub project_order: ProjectOrder,
    /// Keys of project groups in the user's order.
    pub manual_order: Vec<String>,
    /// Only these project groups, or all if empty.
    pub projects: BTreeSet<String>,
    pub hidden_environments: BTreeSet<String>,
    pub open_sections: HashSet<Section>,
    pub closed_folders: HashSet<String>,
    /// Groups opened or closed against how their section starts, oldest first.
    pub toggled_groups: Vec<String>,
}

impl Default for SidebarPreferences {
    fn default() -> Self {
        Self {
            by_project: false,
            working_section: true,
            grouping: Grouping::default(),
            project_order: ProjectOrder::default(),
            manual_order: vec![],
            projects: BTreeSet::new(),
            hidden_environments: BTreeSet::new(),
            open_sections: HashSet::new(),
            closed_folders: HashSet::new(),
            toggled_groups: vec![],
        }
    }
}
