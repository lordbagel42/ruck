//! Who reports to whom.

use serde_json::{Value, json};

use crate::seed::ME;
use crate::world::World;

/// A person and the people who report to them.
const TEAMS: &[(&str, &[&str])] = &[
    ("UADA", &["UESME", "ULEO", "UBRAM", "UGRACE", "UCHIYO"]),
    (
        "ULEO",
        &[
            "UDMITRI", "UFARID", "UHUGO", "UJONAS", "UKAVYA", "UPRIYA", "USAM", "UWREN", ME,
        ],
    ),
    ("UESME", &["UQUINN", "UMINA", "UZOE"]),
    ("UBRAM", &["UINES", "UVIKTOR", "UYUSUF"]),
    ("UCHIYO", &["UROSA", "UXIAO"]),
    (ME, &["UTOMO", "UUMA"]),
];

fn reports(user: &str) -> &'static [&'static str] {
    let team = TEAMS.iter().find(|(lead, _)| *lead == user);
    team.map_or(&[], |(_, team)| team)
}

fn lead(user: &str) -> Option<&'static str> {
    let team = TEAMS.iter().find(|(_, team)| team.contains(&user));
    team.map(|(lead, _)| *lead)
}

/// The part of a profile with the lead and the reports.
pub fn section(user: &str) -> Value {
    let person = |key: &str, label: &str, persons: Vec<&str>| {
        json!({
            "__typename": "ProfilePersonElement", "elementId": format!("Pe0{key}"),
            "elementKey": key, "label": label, "type": "PERSON", "isHidden": false,
            "isScimManaged": true, "persons": persons,
            "permissions": {"ui": false, "api": false, "scim": true},
        })
    };
    json!({
        "sectionId": "Ps0PEOPLE", "type": "PEOPLE", "label": "Organization", "order": 3,
        "isHidden": false, "profileElements": [
            person("custom_manager", "Manager", lead(user).into_iter().collect()),
            person("custom_report", "Direct reports", reports(user).to_vec()),
        ],
    })
}

impl World {
    /// The people around one person: first the reports, then the person, then each lead above.
    pub fn org_chart(&self, user: &str) -> Result<Value, &'static str> {
        if !self.users.contains_key(user) {
            return Err("user_not_found");
        }
        let card = |id: &str| json!({"user_id": id, "report_count": reports(id).len()});
        let cards = |ids: &[&str]| ids.iter().map(|id| card(id)).collect::<Vec<_>>();
        let mut levels = vec![json!({"focus": null, "peers": cards(reports(user))})];
        let mut at = user;
        loop {
            let above = lead(at);
            let peers = above.map_or_else(|| vec![card(at)], |lead| cards(reports(lead)));
            levels.push(json!({"focus": card(at), "peers": peers}));
            match above {
                Some(lead) => at = lead,
                None => return Ok(json!({"levels": levels})),
            }
        }
    }
}
