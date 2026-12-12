use serde::Deserialize;

/// Response body of `GET /liveclientdata/eventdata`.
#[derive(Debug, Clone, Deserialize)]
pub struct EventData {
    #[serde(rename = "Events")]
    pub events: Vec<RawEvent>,
}

/// One raw Live Client Data event. Field set is the union of all event
/// types in Riot's sample (ddoc §5a) — absent fields deserialize to None.
#[derive(Debug, Clone, Deserialize)]
pub struct RawEvent {
    #[serde(rename = "EventID")]
    pub event_id: u64,
    #[serde(rename = "EventName")]
    pub event_name: String,
    /// Seconds of game time.
    #[serde(rename = "EventTime")]
    pub event_time: f64,
    #[serde(rename = "KillerName")]
    pub killer_name: Option<String>,
    #[serde(rename = "VictimName")]
    pub victim_name: Option<String>,
    #[serde(rename = "Assisters", default)]
    pub assisters: Vec<String>,
    #[serde(rename = "KillStreak")]
    pub kill_streak: Option<u32>,
    #[serde(rename = "DragonType")]
    pub dragon_type: Option<String>,
    /// String "True"/"False" in Riot's sample, not a bool.
    #[serde(rename = "Stolen")]
    pub stolen: Option<String>,
    #[serde(rename = "TurretKilled")]
    pub turret_killed: Option<String>,
    #[serde(rename = "InhibKilled")]
    pub inhib_killed: Option<String>,
    #[serde(rename = "Acer")]
    pub acer: Option<String>,
    #[serde(rename = "AcingTeam")]
    pub acing_team: Option<String>,
    // Community-observed fields (FirstBlood / GameEnd) — defensive only.
    #[serde(rename = "Recipient")]
    pub recipient: Option<String>,
    #[serde(rename = "Result")]
    pub result: Option<String>,
}

/// Response body of `GET /liveclientdata/playerlist`.
#[derive(Debug, Clone, Deserialize)]
pub struct PlayerListEntry {
    #[serde(rename = "summonerName", default)]
    pub summoner_name: String,
    #[serde(rename = "riotId")]
    pub riot_id: Option<String>,
    #[serde(rename = "championName", default)]
    pub champion_name: String,
    #[serde(rename = "team", default)]
    pub team: String,
    #[serde(default, deserialize_with = "deserialize_items")]
    pub items: Vec<PlayerItemEntry>,
    #[serde(rename = "summonerSpells", default)]
    pub summoner_spells: PlayerSummonerSpells,
    #[serde(rename = "scores", default)]
    pub scores: PlayerScores,
}

// Practice Tool dummies can return an error object for every player-specific
// field. Scores and spells already default missing fields, but items is a list.
fn deserialize_items<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<Vec<PlayerItemEntry>, D::Error> {
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Inventory {
        Items(Vec<PlayerItemEntry>),
        Unavailable {
            #[serde(rename = "error")]
            _error: String,
        },
    }

    match Inventory::deserialize(deserializer)? {
        Inventory::Items(items) => Ok(items),
        Inventory::Unavailable { .. } => Ok(Vec::new()),
    }
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct PlayerItemEntry {
    #[serde(rename = "canUse", default)]
    pub can_use: bool,
    #[serde(rename = "itemID", alias = "itemId", alias = "id", default)]
    pub item_id: u32,
    #[serde(rename = "displayName", default)]
    pub display_name: String,
    #[serde(default)]
    pub slot: Option<u32>,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct PlayerSummonerSpells {
    #[serde(rename = "summonerSpellOne")]
    pub one: Option<PlayerSummonerSpellEntry>,
    #[serde(rename = "summonerSpellTwo")]
    pub two: Option<PlayerSummonerSpellEntry>,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct PlayerSummonerSpellEntry {
    #[serde(rename = "displayName", default)]
    pub display_name: String,
    #[serde(rename = "rawDisplayName", default)]
    pub raw_display_name: String,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct PlayerScores {
    #[serde(default)]
    pub kills: u32,
    #[serde(default)]
    pub deaths: u32,
    #[serde(default)]
    pub assists: u32,
    #[serde(rename = "creepScore", default)]
    pub creep_score: Option<u32>,
}

#[cfg(test)]
mod tests {
    use super::*;

    // Shaped like Riot's official liveclientdata_events.json sample.
    const FIXTURE: &str = r#"{
      "Events": [
        { "EventID": 0, "EventName": "GameStart", "EventTime": 0.05 },
        { "EventID": 3, "EventName": "ChampionKill", "EventTime": 300.2,
          "VictimName": "Shaco", "KillerName": "Teemo", "Assisters": ["Lux"] },
        { "EventID": 4, "EventName": "Multikill", "EventTime": 305.0,
          "KillerName": "Teemo", "KillStreak": 2 },
        { "EventID": 5, "EventName": "DragonKill", "EventTime": 1000.4,
          "DragonType": "Earth", "Stolen": "False",
          "KillerName": "Teemo", "Assisters": [] }
      ]
    }"#;

    #[test]
    fn parses_riot_sample_shaped_payload() {
        let data: EventData = serde_json::from_str(FIXTURE).unwrap();
        assert_eq!(data.events.len(), 4);

        let kill = &data.events[1];
        assert_eq!(kill.event_id, 3);
        assert_eq!(kill.event_name, "ChampionKill");
        assert_eq!(kill.killer_name.as_deref(), Some("Teemo"));
        assert_eq!(kill.victim_name.as_deref(), Some("Shaco"));
        assert_eq!(kill.assisters, vec!["Lux".to_string()]);

        let multi = &data.events[2];
        assert_eq!(multi.kill_streak, Some(2));
        assert!(
            multi.assisters.is_empty(),
            "missing Assisters defaults to empty"
        );

        let dragon = &data.events[3];
        assert_eq!(dragon.dragon_type.as_deref(), Some("Earth"));
        assert_eq!(dragon.stolen.as_deref(), Some("False"));
    }

    #[test]
    fn unknown_event_names_still_parse() {
        let json = r#"{ "Events": [
          { "EventID": 9, "EventName": "SomeFutureThing", "EventTime": 12.0 }
        ] }"#;
        let data: EventData = serde_json::from_str(json).unwrap();
        assert_eq!(data.events[0].event_name, "SomeFutureThing");
    }

    #[test]
    fn malformed_inventory_is_not_treated_as_unavailable() {
        let json = r#"{"items": {"itemID": 3340}}"#;
        assert!(serde_json::from_str::<PlayerListEntry>(json).is_err());
    }

    #[test]
    fn parses_player_list_entries_for_summary() {
        let json = r#"[
          {
            "summonerName": "dain",
            "riotId": "Dain#NA1",
            "championName": "Nautilus",
            "team": "ORDER",
            "scores": { "kills": 3, "deaths": 4, "assists": 23, "creepScore": 187 }
          }
        ]"#;
        let players: Vec<PlayerListEntry> = serde_json::from_str(json).unwrap();
        assert_eq!(players[0].summoner_name, "dain");
        assert_eq!(players[0].riot_id.as_deref(), Some("Dain#NA1"));
        assert_eq!(players[0].champion_name, "Nautilus");
        assert_eq!(players[0].team, "ORDER");
        assert_eq!(players[0].scores.kills, 3);
        assert_eq!(players[0].scores.deaths, 4);
        assert_eq!(players[0].scores.assists, 23);
        assert_eq!(players[0].scores.creep_score, Some(187));
    }
}
