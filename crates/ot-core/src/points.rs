//! Channel points balance, available bonus lookup, claim mutation, and watch-time bonus schedule,
//! ported from bolli-twitch: `src/twitch/api/points.ts` and `src/twitch/player/watch-time.ts`.
//!
//! Verified read-only against Twitch GQL with the TV client id (`ue6666qo983tsx6so1t0vnawi233wa`)
//! and the existing OAuth scopes in [`crate::auth`]:
//! - `PointsBonus` (`balance` + `availableClaim { id }`) works with `Authorization: OAuth <token>`
//!   and no integrity token.
//! - `ClaimBonus` (`claimCommunityPoints`) mirrors bolli's mutation verbatim; **never executed
//!   automatically by tests**.

use crate::twitch::Twitch;
use anyhow::{ensure, Context};
use serde_json::{json, Value};

/// Bolli `player/watch-time.ts` constants.
pub const SPADE_URL: &str = "https://spade.twitch.tv/track";
pub const MINUTE_MS: u64 = 60_000;
pub const TICK_MS: u64 = 1_000;
/// Minutes between bonus checks until the first bonus in a watch session is claimed.
pub const BONUS_EVERY: u32 = 5;
/// Minutes to wait after a claimed bonus before checking every minute (Twitch offers ~every 15 m).
pub const BONUS_AFTER_CLAIM: u32 = 14;
/// Player name reported by Twitch's TV app in `minute-watched` events.
pub const PLAYER: &str = "pulsar";

/// Read-only GQL query for channel points balance and claimable bonus (bolli `api/points.ts`
/// `BONUS` + `balance`).
pub const POINTS_QUERY: &str = "query PointsBonus($login: String) { user(login: $login) { id login channel { id self { communityPoints { balance availableClaim { id } } } } } }";

/// Exact bolli `api/points.ts` `CLAIM` mutation.
pub const CLAIM_BONUS_MUTATION: &str = "mutation ClaimBonus($input: ClaimCommunityPointsInput!) { claimCommunityPoints(input: $input) { claim { pointsEarnedTotal } error { code } } }";

/// Signed-in viewer's channel points state in a channel.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChannelPoints {
    pub channel_id: String,
    pub login: String,
    pub balance: u64,
    /// Present when Twitch currently offers a clickable channel-points bonus chest.
    pub available_claim_id: Option<String>,
}

/// Outcome of `claimCommunityPoints`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClaimResult {
    pub points_earned: u64,
    pub error_code: Option<String>,
}

/// Parses the `data` object returned by [`POINTS_QUERY`].
pub fn parse_channel_points(data: &Value) -> anyhow::Result<ChannelPoints> {
    let user = data.get("user").filter(|v| !v.is_null()).context("channel not found")?;
    let channel = user.get("channel").filter(|v| !v.is_null()).context("channel missing")?;
    let channel_id = channel["id"]
        .as_str()
        .or_else(|| user["id"].as_str())
        .filter(|s| !s.is_empty())
        .context("channel.id")?
        .to_string();
    let login = user["login"].as_str().unwrap_or_default().to_string();
    let cp = &channel["self"]["communityPoints"];
    if cp.is_null() {
        anyhow::bail!("communityPoints unavailable (not signed in or channel points disabled)");
    }
    let balance = cp["balance"].as_u64().unwrap_or(0);
    let available_claim_id = cp["availableClaim"]["id"]
        .as_str()
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    Ok(ChannelPoints { channel_id, login, balance, available_claim_id })
}

/// Parses the `data` object returned by [`CLAIM_BONUS_MUTATION`].
pub fn parse_claim_result(data: &Value) -> ClaimResult {
    let r = &data["claimCommunityPoints"];
    let error_code = r["error"]["code"]
        .as_str()
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    let points_earned = if error_code.is_none() {
        r["claim"]["pointsEarnedTotal"].as_u64().unwrap_or(0)
    } else {
        0
    };
    ClaimResult { points_earned, error_code }
}

/// Queries the signed-in viewer's channel points balance and claimable bonus (read-only).
pub fn channel_points(tw: &Twitch, login: &str) -> anyhow::Result<ChannelPoints> {
    ensure!(tw.auth.is_some(), "not signed in");
    let data = tw.gql(POINTS_QUERY, json!({ "login": login.to_lowercase() }), false)?;
    let mut pts = parse_channel_points(&data)?;
    if pts.login.is_empty() {
        pts.login = login.to_lowercase();
    }
    Ok(pts)
}

/// Claims a known channel-points bonus id using bolli's `claimCommunityPoints` mutation.
pub fn claim_bonus_by_id(tw: &Twitch, channel_id: &str, claim_id: &str) -> anyhow::Result<ClaimResult> {
    ensure!(tw.auth.is_some(), "not signed in");
    let data = tw.gql(
        CLAIM_BONUS_MUTATION,
        json!({ "input": { "channelID": channel_id, "claimID": claim_id } }),
        false,
    )?;
    Ok(parse_claim_result(&data))
}

/// Checks if a bonus is available in `login` and, if so, claims it (`api/points.ts` `claimBonus`).
/// Returns `Ok(None)` when no bonus is currently available.
pub fn claim_bonus(tw: &Twitch, login: &str) -> anyhow::Result<Option<ClaimResult>> {
    let pts = channel_points(tw, login)?;
    let Some(claim_id) = pts.available_claim_id else {
        return Ok(None);
    };
    Ok(Some(claim_bonus_by_id(tw, &pts.channel_id, &claim_id)?))
}

// ---------------------------------------------------------------------------
// Pure watch-time & bonus polling scheduler (`player/watch-time.ts`)
// ---------------------------------------------------------------------------

/// Pure predicate matching `watch-time.ts` line 88: whether to ask Twitch for a bonus on this minute.
pub fn should_check_bonus(minutes: u32, bonus_at: u32, claim_enabled: bool) -> bool {
    claim_enabled && minutes >= bonus_at
}

/// Next minute to ask after a bonus check was issued (`watch-time.ts` line 90).
pub fn next_bonus_after_check(minutes: u32, claimed_one: bool) -> u32 {
    minutes + if claimed_one { 1 } else { BONUS_EVERY }
}

/// Next minute to ask after a bonus was successfully claimed (`watch-time.ts` line 103).
pub fn next_bonus_after_claim(minutes: u32) -> u32 {
    minutes + BONUS_AFTER_CLAIM
}

/// Outcome of advancing [`WatchTimeSchedule`] by `dt_ms`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WatchTick {
    /// `Some(minutes_logged)` whenever a played minute completed and should be reported to Spade.
    pub report_minute: Option<u32>,
    /// True when the bonus query/claim should also be triggered on this minute.
    pub check_bonus: bool,
}

/// Pure, deterministic scheduler ported from bolli `player/watch-time.ts`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WatchTimeSchedule {
    minutes: u32,
    first_ms: u64,
    played_ms: u64,
    bonus_at: u32,
    claimed_one: bool,
}

impl WatchTimeSchedule {
    /// Creates a new schedule. `first_ms` is the initial staggered first-minute delay in ms
    /// (bolli picks `1000 * floor(60 * random())`, clamped here to `0..MINUTE_MS`).
    pub fn new(first_ms: u64) -> Self {
        Self {
            minutes: 0,
            first_ms: first_ms.min(MINUTE_MS),
            played_ms: 0,
            bonus_at: 1,
            claimed_one: false,
        }
    }

    pub fn minutes(&self) -> u32 {
        self.minutes
    }

    pub fn bonus_at(&self) -> u32 {
        self.bonus_at
    }

    pub fn claimed_one(&self) -> bool {
        self.claimed_one
    }

    /// Advances playback time by `dt_ms` (typically [`TICK_MS`] = 1000 ms).
    /// When `playing` is false (buffering, paused, hidden), no time accumulates.
    pub fn step(&mut self, dt_ms: u64, playing: bool, claim_enabled: bool) -> WatchTick {
        if !playing {
            return WatchTick { report_minute: None, check_bonus: false };
        }
        self.played_ms += dt_ms;
        let threshold = if self.minutes > 0 { MINUTE_MS } else { self.first_ms };
        if self.played_ms >= threshold {
            self.played_ms = 0;
            self.minutes += 1;
            let check = should_check_bonus(self.minutes, self.bonus_at, claim_enabled);
            if check {
                self.bonus_at = next_bonus_after_check(self.minutes, self.claimed_one);
            }
            WatchTick { report_minute: Some(self.minutes), check_bonus: check }
        } else {
            WatchTick { report_minute: None, check_bonus: false }
        }
    }

    /// Updates the schedule when a bonus check at `at_minute` yielded `points > 0`.
    pub fn on_bonus_claimed(&mut self, at_minute: u32) {
        self.claimed_one = true;
        self.bonus_at = next_bonus_after_claim(at_minute);
    }
}

/// Spade takes the JSON list of events in base64 as a form's data field.
pub fn b64(b: &[u8]) -> String {
    const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(b.len().div_ceil(3) * 4);
    for c in b.chunks(3) {
        let n = (c[0] as u32) << 16 | (*c.get(1).unwrap_or(&0) as u32) << 8 | *c.get(2).unwrap_or(&0) as u32;
        for i in 0..4 {
            if i <= c.len() {
                out.push(T[(n >> (18 - 6 * i) & 63) as usize] as char);
            } else {
                out.push('=');
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_real_channel_points_fixture_and_available_claim() {
        let raw: Value = serde_json::from_str(include_str!("../tests/fixtures/channel_points_real.json")).unwrap();
        let pts = parse_channel_points(&raw).unwrap();
        assert_eq!(pts.login, "channel_e");
        assert_eq!(pts.channel_id, "90000023");
        assert!(pts.available_claim_id.is_none());

        let with_claim = json!({
            "user": {
                "id": "900000026",
                "login": "channel_f",
                "channel": {
                    "id": "900000026",
                    "self": {
                        "communityPoints": {
                            "balance": 12345,
                            "availableClaim": { "id": "claim-uuid-123" }
                        }
                    }
                }
            }
        });
        let pts2 = parse_channel_points(&with_claim).unwrap();
        assert_eq!(pts2.channel_id, "900000026");
        assert_eq!(pts2.balance, 12345);
        assert_eq!(pts2.available_claim_id.as_deref(), Some("claim-uuid-123"));
    }

    #[test]
    fn parse_claim_result_ok_and_error() {
        let ok = json!({
            "claimCommunityPoints": {
                "claim": { "pointsEarnedTotal": 50 },
                "error": null
            }
        });
        assert_eq!(
            parse_claim_result(&ok),
            ClaimResult { points_earned: 50, error_code: None }
        );

        let err = json!({
            "claimCommunityPoints": {
                "claim": null,
                "error": { "code": "NOT_FOUND" }
            }
        });
        assert_eq!(
            parse_claim_result(&err),
            ClaimResult { points_earned: 0, error_code: Some("NOT_FOUND".into()) }
        );
    }

    #[test]
    fn watch_time_schedule_cadence_before_and_after_claim() {
        let mut s = WatchTimeSchedule::new(10_000);

        // Paused seconds do not count.
        for _ in 0..20 {
            assert_eq!(s.step(TICK_MS, false, true), WatchTick { report_minute: None, check_bonus: false });
        }

        // First minute fires after staggered 10s, and checks bonus (minute 1 >= bonus_at 1).
        for _ in 0..9 {
            assert_eq!(s.step(TICK_MS, true, true).report_minute, None);
        }
        let t1 = s.step(TICK_MS, true, true);
        assert_eq!(t1, WatchTick { report_minute: Some(1), check_bonus: true });
        // Before any claim, next check is 1 + BONUS_EVERY = 6.
        assert_eq!(s.bonus_at(), 6);

        // Advance minutes 2..=6 (60s each): only minute 6 checks bonus.
        let mut checked = Vec::new();
        for _ in 0..(5 * 60) {
            let tk = s.step(TICK_MS, true, true);
            if tk.check_bonus {
                checked.push(tk.report_minute.unwrap());
            }
        }
        assert_eq!(checked, vec![6]);
        assert_eq!(s.bonus_at(), 11);

        // Suppose minute 6's check claimed a bonus -> next check moves to 6 + 14 = 20.
        s.on_bonus_claimed(6);
        assert!(s.claimed_one());
        assert_eq!(s.bonus_at(), 20);

        // Advance minutes 7..=22 (16 minutes): no checks 7..=19, then checks every minute 20, 21, 22!
        let mut checked_after = Vec::new();
        for _ in 0..(16 * 60) {
            let tk = s.step(TICK_MS, true, true);
            if tk.check_bonus {
                checked_after.push(tk.report_minute.unwrap());
            }
        }
        assert_eq!(checked_after, vec![20, 21, 22]);
    }

    #[test]
    fn watch_time_disabled_never_checks_bonus() {
        let mut s = WatchTimeSchedule::new(0);
        let t1 = s.step(TICK_MS, true, false);
        assert_eq!(t1, WatchTick { report_minute: Some(1), check_bonus: false });
        // bonus_at stays at 1 so enabling it later checks on the very next minute.
        assert_eq!(s.bonus_at(), 1);
    }

    #[test]
    fn b64_matches_btoa() {
        assert_eq!(b64(b"hello"), "aGVsbG8=");
        assert_eq!(b64(b"hi!"), "aGkh");
        assert_eq!(b64(b"a"), "YQ==");
    }
}
