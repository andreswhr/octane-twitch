//! otctl: developer CLI for probing Twitch and running the ad-free proxy. Runs on the PC and, cross-built, on the TV.
//!
//!   otctl top [n]                       live channels by viewers
//!   otctl probe <login>                 variants, segment format, ad markers of the guest stream
//!   otctl proxy <login> [--port 8089] [--height 1080] [--fake-break <start_s>:<len_s> [--fake-all]]
//!                                       ad-free playlist on http://127.0.0.1:<port>/master.m3u8
//!                                       (+ /live.m3u8, /status)
//!
//! Env OT_CONFIG=<file.json> overrides config defaults (see ot_core::config).

use anyhow::{bail, Context, Result};
use std::time::{Duration, Instant};
use ot_core::config::Config;
use ot_core::hls;
use ot_core::twitch::Twitch;

fn log(msg: &str) {
    let t = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
    eprintln!("{:02}:{:02}:{:02} {msg}", (t / 3600) % 24, (t / 60) % 60, t % 60);
}

fn config() -> Result<Config> {
    match std::env::var("OT_CONFIG") {
        Ok(p) => Config::from_json(&std::fs::read_to_string(&p).with_context(|| p.clone())?),
        Err(_) => Ok(Config::default()),
    }
}

fn arg_after(args: &[String], name: &str) -> Option<String> {
    args.iter().position(|a| a == name).and_then(|i| args.get(i + 1).cloned())
}

fn main() -> Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let tw = Twitch::new(config()?, None);
    match args.first().map(String::as_str) {
        Some("top") => {
            let n = args.get(1).and_then(|n| n.parse().ok()).unwrap_or(10);
            for s in tw.top_streams(n)? {
                println!("{:24} {:>7}  {}", s.login, s.viewers, s.game);
            }
        }
        Some("login") => login(&tw)?,
        Some("scopes") => {
            let mut tw = tw;
            tw.auth = Some(saved_token()?);
            println!("{}", ot_core::auth::scopes(&tw)?.join(" "));
        }
        Some("following") => {
            let mut tw = tw;
            tw.auth = Some(saved_token()?);
            println!("signed in as {}", ot_core::auth::current_user(&tw)?);
            for s in ot_core::auth::followed_live(&tw, 30)? {
                println!("{:24} {:>7}  {}  | {}", s.login, s.viewers, s.game, s.title.chars().take(50).collect::<String>());
            }
        }
        Some("followed") => {
            let mut tw = tw;
            tw.auth = Some(saved_token()?);
            let list = ot_core::follow::followed_all(&tw)?;
            for ch in &list {
                let status = if ch.live { "LIVE" } else { "offline" };
                println!("{:24} {:7}  {}", ch.login, status, ch.game);
            }
        }
        Some("isfollowing") => {
            let mut tw = tw;
            tw.auth = Some(saved_token()?);
            let login = args.get(1).context("isfollowing <login>")?;
            println!("{}", ot_core::follow::is_following(&tw, login)?);
        }
        Some("follow") => {
            let login = args.get(1).context("follow <login>")?;
            let mut tw = tw;
            tw.auth = Some(saved_token()?);
            let ok = ot_core::follow::follow_channel(&tw, login)?;
            println!("follow {login}: {}", if ok { "following" } else { "not confirmed" });
        }
        Some("unfollow") => {
            let login = args.get(1).context("unfollow <login>")?;
            let mut tw = tw;
            tw.auth = Some(saved_token()?);
            let ok = ot_core::follow::unfollow_channel(&tw, login)?;
            println!("unfollow {login}: {}", if ok { "unfollowed" } else { "not confirmed" });
        }
        Some("videos") => cmd_videos(&tw, &args)?,
        // The player's live line and the recording live rewind plays (read-only).
        Some("liveinfo") => println!("{:?}", ot_core::vod::live_info(&tw, args.get(1).context("liveinfo <login>")?)?),
        Some("clips") => cmd_clips(&tw, &args)?,
        Some("vod") => {
            let id = args.get(1).context("vod <id>")?;
            let p = ot_core::vodplay::probe_vod(&tw, id)?;
            for v in &p.variants {
                println!("variant {:8} {}x{} {:>5.1}fps {:>8}bps {}", v.name, v.width, v.height, v.fps, v.bandwidth, v.codecs);
            }
            println!(
                "media: {} segments ({:.0}s), fMP4={}, ended={}, ad_by_live_title={}, stitched_ad={}, ad_daterange={}, muted={}",
                p.media.segments.len(),
                p.total_duration,
                p.is_fmp4,
                p.media.ended,
                p.ad_segments_by_live_title,
                p.stitched_ad_segments,
                p.media.ad_daterange,
                p.muted_segments
            );
            // The muted stretches, joined (as the app reads them: hls::muted_ranges).
            let (mut t, mut runs): (f64, Vec<(f64, f64)>) = (0.0, Vec::new());
            for sg in &p.media.segments {
                if sg.uri.contains("-muted.") {
                    match runs.last_mut() {
                        Some(r) if (r.1 - t).abs() < 1e-6 => r.1 = t + sg.duration,
                        _ => runs.push((t, t + sg.duration)),
                    }
                }
                t += sg.duration;
            }
            for (a, b) in runs {
                println!("muted {a:.0}s..{b:.0}s ({:.0}s)", b - a);
            }
        }
        Some("clip") => {
            let slug = args.get(1).context("clip <slug>")?;
            let cp = ot_core::vodplay::clip_playback(&tw, slug)?;
            println!("clip {} ({}s) | {}", cp.slug, cp.duration_seconds, cp.title);
            for f in &cp.files {
                // Print only unsigned source_url; never print token or sig.
                println!("quality {:8} {}x{} {:>2}fps  {}", f.name, f.width, f.height, f.fps, f.source_url);
            }
        }
        Some("vodchat") => cmd_vodchat(&tw, &args)?,
        Some("gate") => {
            // gate <live|vod|clip> <login|id|slug>: Twitch's content gate (read only, as a guest).
            let kind = match args.get(1).map(String::as_str) {
                Some("live") => ot_core::gate::Kind::Live,
                Some("vod") => ot_core::gate::Kind::Vod,
                Some("clip") => ot_core::gate::Kind::Clip,
                _ => anyhow::bail!("gate <live|vod|clip> <id>"),
            };
            let id = args.get(2).context("gate <live|vod|clip> <id>")?;
            let g = ot_core::gate::gate_info(&tw, kind, id)?;
            println!("mature={} restricted={} gate={:?} labels={:?}", g.mature, g.restricted, g.gate, g.labels);
            let m = ot_core::gate::gate_model(&g, id);
            println!("prompt: {} | {} | {} | {} | {:?}", m.title, m.strong, m.labels, m.bottom, m.buttons.iter().map(|b| &b.0).collect::<Vec<_>>());
        }
        Some("points") => {
            let login = args.get(1).context("points <login>")?;
            let mut tw = tw;
            tw.auth = Some(saved_token()?);
            let p = ot_core::points::channel_points(&tw, login)?;
            match &p.available_claim_id {
                Some(cid) => println!("{} (id {}): {} points | bonus AVAILABLE (claim_id={})", p.login, p.channel_id, p.balance, cid),
                None => println!("{} (id {}): {} points | no bonus available", p.login, p.channel_id, p.balance),
            }
        }
        Some("claim") => {
            let login = args.get(1).context("claim <login>")?;
            let mut tw = tw;
            tw.auth = Some(saved_token()?);
            match ot_core::points::claim_bonus(&tw, login)? {
                Some(r) if r.error_code.is_none() => println!("claim {login}: +{} points", r.points_earned),
                Some(r) => println!("claim {login}: error {:?}", r.error_code),
                None => println!("claim {login}: no bonus available"),
            }
        }
        Some("chat") => cmd_chat(&tw, &args)?,
        Some("browse") => {
            for c in ot_core::browse::top_categories(&tw, 8)? {
                println!("{:40} {:>7}", c.display_name, c.viewers);
            }
            if let Some(name) = args.get(1) {
                for s in ot_core::browse::category_streams(&tw, name, 5)? {
                    println!("  {:24} {:>7}  {}", s.login, s.viewers, s.title.chars().take(50).collect::<String>());
                }
            }
        }
        Some("search") => {
            let term = args.get(1).context("search <term>")?;
            let r = ot_core::browse::search(&tw, term)?;
            println!("channels: {}", r.channels.iter().take(8).map(|c| format!("{}{}", c.login, if c.live.is_some() { "*" } else { "" })).collect::<Vec<_>>().join(", "));
            println!("related: {}", r.related.iter().take(6).map(|s| format!("{} ({})", s.login, s.viewers)).collect::<Vec<_>>().join(", "));
            println!("categories: {}", r.categories.iter().take(6).map(|c| c.display_name.clone()).collect::<Vec<_>>().join(", "));
            println!("videos: {}", r.videos.iter().take(4).map(|v| format!("{} {}s {}", v.id, v.length_seconds, v.channel_login)).collect::<Vec<_>>().join(", "));
            let prefix: String = term.chars().take(3).collect();
            let sg = ot_core::browse::suggest(&tw, &prefix)?;
            println!("suggest '{}': {}", prefix, sg.iter().map(|s| format!("{}[{:?}]", s.text, s.kind)).collect::<Vec<_>>().join(", "));
        }
        Some("favorites") => cmd_favorites(&tw, &args)?,
        Some("history") => cmd_history(&args)?,
        Some("probe") => probe(&tw, args.get(1).context("probe <login>")?)?,
        // Issue 1 (read-only): what a re-resolve joins compared with what the session before had handed out, and
        // where the backup way's edge stands against main's, by the segments' dates.
        Some("rejoin") => rejoin(&tw, args.get(1).context("rejoin <login>")?)?,
        Some("proxy") => {
            let login = args.get(1).context("proxy <login>")?.clone();
            let port: u16 = arg_after(&args, "--port").and_then(|p| p.parse().ok()).unwrap_or(8089);
            let height: u32 = arg_after(&args, "--height").and_then(|p| p.parse().ok()).unwrap_or(1080);
            let fake = arg_after(&args, "--fake-break").map(|f| {
                let (s, l) = f.split_once(':').unwrap_or((&f, "20"));
                let parse_secs = |raw: &str, def: f64| -> Duration {
                    let v = raw.parse::<f64>().ok().filter(|x| x.is_finite() && *x >= 0.0).unwrap_or(def);
                    Duration::from_secs_f64(v)
                };
                (parse_secs(s, 30.0), parse_secs(l, 20.0))
            });
            let delay = arg_after(&args, "--delay").and_then(|d| d.parse().ok()).unwrap_or(0);
            proxy(tw, &login, port, height, delay, !args.iter().any(|a| a == "--ads"), args.iter().any(|a| a == "--account"), fake, args.iter().any(|a| a == "--fake-all"))?;
        }
        Some("dlserve") => {
            let port: u16 = arg_after(&args, "--port").and_then(|s| s.parse().ok()).unwrap_or(0);
            let mins: u64 = arg_after(&args, "--minutes").and_then(|s| s.parse().ok()).unwrap_or(10);
            let auth = saved_token().ok();
            let srv = ot_core::dlserve::DlServer::start_on(
                port,
                auth,
                Duration::from_secs(mins * 60),
                std::sync::Arc::new(log),
            )?;
            println!("{}", srv.url);
            while srv.alive() {
                std::thread::sleep(Duration::from_millis(250));
            }
            eprintln!("dlserve: stopped");
        }
        Some("quality") => quality_test(tw, args.get(1).context("quality <login>")?)?,
        // What the signed-in viewer's list adds to the guest's (Twitch's 1440p); no login: the top 30 live channels.
        Some("high") => {
            let mut tw = tw;
            let logins: Vec<String> = match args.get(1) {
                Some(l) => vec![l.clone()],
                None => tw.top_streams(30)?.into_iter().map(|s| s.login).collect(),
            };
            tw.auth = Some(saved_token()?);
            let cfg = tw.cfg.clone();
            for login in logins {
                let guest = tw.live_token(&login, &cfg.main_player_type, &cfg.platform).and_then(|t| tw.get(&tw.live_master_url(&login, &t)));
                let acct = tw.live_token_as(&login, &cfg.main_player_type, &cfg.platform, false).and_then(|t| {
                    let u = tw.live_master_url_high(&login, &t);
                    tw.get(&u).map(|m| (u, m))
                });
                match (guest, acct) {
                    (Ok(g), Ok((u, a))) => {
                        let extra = ot_core::hls::extra_variants(&ot_core::hls::parse_master(&g, ""), &ot_core::hls::parse_master(&a, &u));
                        let names: Vec<String> = extra.iter().map(|v| format!("{} {}", v.name, v.codecs)).collect();
                        println!("{login}: {}", if names.is_empty() { "-".to_string() } else { names.join(", ") });
                    }
                    (g, a) => println!("{login}: guest {} account {}", g.is_ok(), a.is_ok()),
                }
            }
        }
        _ => bail!("usage: otctl top [n] | login | following | followed | follow <login> | unfollow <login> | favorites <login1,login2,...> | history <dir> | videos <login> [archive|highlight|upload] | clips <login> [day|week|month|all] | vod <id> | clip <slug> | vodchat <id> [sec] | points <login> | claim <login> | chat <login> [secs] | browse [game] | search <term> | probe <login> | proxy <login> [--port N] [--height H] [--fake-break S:L [--fake-all]]"),
    }
    Ok(())
}

fn fmt_dur(secs: u64) -> String {
    let h = secs / 3600;
    let m = (secs % 3600) / 60;
    let s = secs % 60;
    if h > 0 { format!("{h}:{m:02}:{s:02}") } else { format!("{m}:{s:02}") }
}

fn fmt_segments(parts: &[ot_core::chatmsg::Segment]) -> String {
    let mut out = String::new();
    for p in parts {
        match p {
            ot_core::chatmsg::Segment::Text(t) => out.push_str(t),
            ot_core::chatmsg::Segment::Emote(e) => {
                let anim = if e.animated { "*" } else { "" };
                out.push_str(&format!("[emote:{}{anim}]", e.name));
            }
            ot_core::chatmsg::Segment::Link(l) => out.push_str(&format!("[link:{l}]")),
            ot_core::chatmsg::Segment::Highlight(h) => out.push_str(&format!("[*{h}*]")),
        }
    }
    out
}

/// Where the account's token is kept (OT_TOKEN_FILE, else ./out/token.json); never printed.
fn token_file() -> String {
    std::env::var("OT_TOKEN_FILE").unwrap_or_else(|_| "out/token.json".into())
}

fn saved_token() -> Result<String> {
    let v: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(token_file()).context("no saved sign-in: run `otctl login`")?)?;
    Ok(v["token"].as_str().context("token")?.to_string())
}

/// Device-code sign-in: shows the code, waits until the viewer allows it, keeps the token.
fn login(tw: &Twitch) -> Result<()> {
    let dc = ot_core::auth::device_start(tw)?;
    println!("Open {} and enter the code {}  (expires in {} min)", dc.verification_uri, dc.user_code, dc.expires_in / 60);
    let t0 = Instant::now();
    let mut every = Duration::from_secs(dc.interval.max(2));
    loop {
        std::thread::sleep(every);
        match ot_core::auth::device_poll(tw, &dc.device_code)? {
            ot_core::auth::Poll::Pending => {}
            ot_core::auth::Poll::SlowDown => every += Duration::from_secs(2),
            ot_core::auth::Poll::Token(t) => {
                let mut tw2 = Twitch::new(tw.cfg.clone(), Some(tw.device_id().to_string()));
                tw2.auth = Some(t.clone());
                let user = ot_core::auth::current_user(&tw2)?;
                let path = token_file();
                if let Some(parent) = std::path::Path::new(&path).parent().filter(|p| !p.as_os_str().is_empty()) {
                    std::fs::create_dir_all(parent)?;
                }
                std::fs::write(&path, serde_json::json!({ "token": t, "login": user }).to_string())?;
                #[cfg(unix)]
                {
                    use std::os::unix::fs::PermissionsExt;
                    let _ = std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600));
                }
                println!("signed in as {user} after {:?}; token kept in {path}", t0.elapsed());
                return Ok(());
            }
        }
        if t0.elapsed().as_secs() > dc.expires_in {
            bail!("the code expired");
        }
    }
}

fn edge(tw: &Twitch, login: &str, player_type: &str, platform: &str) -> Result<Vec<hls::Segment>> {
    let t = tw.live_token(login, player_type, platform)?;
    let mu = tw.live_master_url(login, &t);
    let vs = hls::parse_master(&tw.get(&mu)?, &mu);
    let v = hls::pick(&vs, 1080).context("no variants")?;
    Ok(hls::parse_media(&tw.get(&v.uri)?, &v.uri, &tw.cfg.ad_class).segments)
}

fn rejoin(tw: &Twitch, login: &str) -> Result<()> {
    let show = |name: &str, s: &[hls::Segment]| {
        for x in s.iter().rev().take(4).rev() {
            println!("  {name:8} seq {:>6} {:>5.2}s {} {}", x.seq, x.duration, x.program_date_time.as_deref().unwrap_or("-"), x.title);
        }
    };
    let (pt, pf) = (tw.cfg.main_player_type.clone(), tw.cfg.platform.clone());
    let a = edge(tw, login, &pt, &pf)?;
    show("first", &a);
    let b = edge(tw, login, &pt, &pf)?;
    show("again", &b);
    let mut c = ot_core::live::Cursor::default();
    c.select(a.clone());
    c.drop_cursor();
    let joined = c.select(b);
    let last = a.last().and_then(|s| s.program_date_time.clone()).unwrap_or_default();
    let repeated = joined.iter().filter(|s| s.program_date_time.as_deref().is_some_and(|d| d <= last.as_str())).count();
    println!("a re-resolve joins {} segments, {repeated} of them already handed out", joined.len());
    if let Some(w) = tw.cfg.backup.first() {
        show("backup", &edge(tw, login, &w.player_type, &w.platform)?);
    }
    Ok(())
}

fn probe(tw: &Twitch, login: &str) -> Result<()> {
    let t0 = Instant::now();
    let t = tw.live_token(login, &tw.cfg.main_player_type, &tw.cfg.platform)?;
    let t_token = t0.elapsed();
    let mu = tw.live_master_url(login, &t);
    let vs = hls::parse_master(&tw.get(&mu)?, &mu);
    let t_master = t0.elapsed();
    for v in &vs {
        println!("variant {:8} {}x{} {:>5.1}fps {:>8}bps {}", v.name, v.width, v.height, v.fps, v.bandwidth, v.codecs);
    }
    let best = vs.first().context("no variants")?;
    let p = hls::parse_media(&tw.get(&best.uri)?, &best.uri, &tw.cfg.ad_class);
    let ads = p.segments.iter().filter(|s| s.is_ad(&tw.cfg.live_title)).count();
    println!(
        "media: {} segments, fMP4={}, ad segments {ads}, ad daterange {}, timings token {:?} master {:?} media {:?}",
        p.segments.len(),
        p.segments.iter().any(|s| s.map.is_some()),
        p.ad_daterange,
        t_token,
        t_master,
        t0.elapsed()
    );
    Ok(())
}

fn proxy(tw: Twitch, login: &str, port: u16, height: u32, delay: u64, block: bool, account: bool, fake: Option<(Duration, Duration)>, fake_all: bool) -> Result<()> {
    let p = ot_core::server::Proxy::start(tw, port, height, std::sync::Arc::new(|m: &str| log(m)))?;
    if account {
        p.set_auth(Some(saved_token()?));
        p.set_as_account(true);
    }
    if let Some((f, l)) = fake {
        p.set_fake_break(f, l);
    }
    p.set_fake_all(fake_all);
    p.set_ads(block, Duration::from_secs(delay));
    p.switch(login);
    log(&format!("serving {} for {login}", p.master_url()));
    loop {
        std::thread::sleep(Duration::from_secs(3600));
    }
}

/// The quality menu's path: a session at Auto, then the same channel again at 480p (what the player does).
fn quality_test(tw: ot_core::twitch::Twitch, login: &str) -> anyhow::Result<()> {
    let p = ot_core::server::Proxy::start(tw, 8097, 1080, std::sync::Arc::new(|m: &str| eprintln!("  {m}")))?;
    let wait_gen = |g: u64| {
        let t = std::time::Instant::now();
        while p.generation() < g && t.elapsed().as_secs() < 30 {
            std::thread::sleep(Duration::from_millis(100));
        }
        t.elapsed().as_millis()
    };
    p.switch(login);
    let ms = wait_gen(1);
    let (q, cur) = p.qualities();
    println!("auto: {cur} after {ms} ms; qualities: {}", q.iter().map(|(n, h)| format!("{n}({h})")).collect::<Vec<_>>().join(", "));
    p.set_max_height(480);
    p.switch(login);
    let ms = wait_gen(2);
    let (_, cur) = p.qualities();
    std::thread::sleep(Duration::from_secs(4));
    let body = ot_core::http::get_text(&ot_core::http::agent("otctl"), "http://127.0.0.1:8097/live.m3u8")?;
    let segs = body.lines().filter(|l| l.starts_with("#EXTINF")).count();
    println!("480: {cur} after {ms} ms; playlist {segs} segments, generation {}", p.generation());
    Ok(())
}

fn cmd_videos(tw: &Twitch, args: &[String]) -> Result<()> {
    let login = args.get(1).context("videos <login> [archive|highlight|upload]")?;
    let kind = match args.get(2).map(String::as_str) {
        Some("archive") => Some(ot_core::vod::VideoKind::Archive),
        Some("highlight") => Some(ot_core::vod::VideoKind::Highlight),
        Some("upload") => Some(ot_core::vod::VideoKind::Upload),
        _ => None,
    };
    if let Some(k) = kind {
        for v in ot_core::vod::videos(&tw, login, Some(k), 20)? {
            println!(
                "{}  {:9}  {:>7}  {:>8}v  {}  {} | {}",
                v.id,
                v.kind.as_str(),
                fmt_dur(v.length_seconds),
                v.views,
                v.published_at.get(..10).unwrap_or(&v.published_at),
                v.game,
                v.title.chars().take(60).collect::<String>()
            );
        }
    } else {
        let page = ot_core::vod::channel_videos(&tw, login)?;
        if let Some(latest) = &page.latest {
            println!(
                "latest {}  {:9}  {:>7}  {:>8}v  {}  {} | {}",
                latest.id,
                latest.kind.as_str(),
                fmt_dur(latest.length_seconds),
                latest.views,
                latest.published_at.get(..10).unwrap_or(&latest.published_at),
                latest.game,
                latest.title.chars().take(60).collect::<String>()
            );
        }
        for shelf in &page.shelves {
            let vids: Vec<_> = shelf
                .items
                .iter()
                .filter_map(|i| match i {
                    ot_core::vod::ShelfItem::Video(v) => Some(v),
                    _ => None,
                })
                .collect();
            if vids.is_empty() {
                continue;
            }
            println!("# {} ({})", shelf.title, vids.len());
            for v in vids {
                println!(
                    "{}  {:9}  {:>7}  {:>8}v  {}  {} | {}",
                    v.id,
                    v.kind.as_str(),
                    fmt_dur(v.length_seconds),
                    v.views,
                    v.published_at.get(..10).unwrap_or(&v.published_at),
                    v.game,
                    v.title.chars().take(60).collect::<String>()
                );
            }
        }
    }
    Ok(())
}

fn cmd_clips(tw: &Twitch, args: &[String]) -> Result<()> {
    let login = args.get(1).context("clips <login> [day|week|month|all]")?;
    let period = match args.get(2).map(String::as_str) {
        Some("day") => ot_core::vod::ClipPeriod::LastDay,
        Some("week") => ot_core::vod::ClipPeriod::LastWeek,
        Some("month") => ot_core::vod::ClipPeriod::LastMonth,
        _ => ot_core::vod::ClipPeriod::AllTime,
    };
    for c in ot_core::vod::clips(&tw, login, period, 20)? {
        println!(
            "{}  {:>3}s  {:>8}v  {}  by:{:<18}  {} | {}",
            c.slug,
            c.duration_seconds,
            c.views,
            c.created_at.get(..10).unwrap_or(&c.created_at),
            c.curator_name.chars().take(18).collect::<String>(),
            c.game,
            c.title.chars().take(50).collect::<String>()
        );
    }
    Ok(())
}

fn cmd_vodchat(tw: &Twitch, args: &[String]) -> Result<()> {
    let id = args.get(1).context("vodchat <id> [segundo]")?;
    let start_s: u64 = args.get(2).and_then(|s| s.parse().ok()).unwrap_or(0);
    let end_s = start_s.saturating_add(30);
    let v = ot_core::vod::video(&tw, id)?;
    let login = v.channel_login.clone();
    let third = match ot_core::emotes::channel_id(&tw, &login) {
        Ok(cid) => ot_core::emotes::load(&tw, &cid),
        Err(_) => std::collections::HashMap::new(),
    };
    println!(
        "vod {} ({}) [{}..{}] | 3rd-party emotes: {}",
        v.id,
        login,
        fmt_dur(start_s),
        fmt_dur(end_s),
        third.len()
    );
    let mut from = ot_core::vodchat::CommentFrom::Offset(start_s);
    let mut printed = 0usize;
    let mut seen = std::collections::HashSet::new();
    for _ in 0..20 {
        let page = ot_core::vodchat::video_comments(&tw, id, &login, &from, &third)?;
        let mut past = false;
        for c in &page.comments {
            if c.at < start_s {
                continue;
            }
            if c.at >= end_s {
                past = true;
                break;
            }
            if !seen.insert(c.message.id.clone()) {
                continue;
            }
            let m = &c.message;
            let badges = if m.badges.is_empty() {
                String::new()
            } else {
                format!("[{}] ", m.badges.iter().map(|b| b.key()).collect::<Vec<_>>().join(","))
            };
            let sep = if m.is_action { " * " } else { ": " };
            println!("[{:>7}] {badges}{}({}){sep}{}", fmt_dur(c.at), m.shown_name, m.color, fmt_segments(&m.parts));
            printed += 1;
        }
        if past {
            break;
        }
        match page.next {
            Some(cur) => from = ot_core::vodchat::CommentFrom::Cursor(cur),
            None => break,
        }
    }
    println!("{printed} messages in {}..{}", fmt_dur(start_s), fmt_dur(end_s));
    Ok(())
}

fn cmd_chat(tw: &Twitch, args: &[String]) -> Result<()> {
    let ch = args.get(1).context("chat <login> [secs]")?;
    let secs: u64 = args.get(2).and_then(|n| n.parse().ok()).unwrap_or(20);
    let t0 = Instant::now();
    let id = ot_core::emotes::channel_id(&tw, ch)?;
    let t_e = Instant::now();
    let third = ot_core::emotes::load(&tw, &id);
    let count = |p: ot_core::emotes::Provider| third.values().filter(|e| e.provider == p).count();
    println!(
        "third-party emotes: {} (7TV {}, BTTV {}, FFZ {}; animated {}) in {:?}",
        third.len(),
        count(ot_core::emotes::Provider::SevenTv),
        count(ot_core::emotes::Provider::Bttv),
        count(ot_core::emotes::Provider::Ffz),
        third.values().filter(|e| e.animated).count(),
        t_e.elapsed()
    );
    let mut c = ot_core::chat::ChatClient::new(ch, None);
    let (mut msgs, mut tw_emotes, mut third_emotes, mut sys_events, mut reconnects) = (0usize, 0usize, 0usize, 0usize, 0usize);
    while t0.elapsed().as_secs() < secs {
        for ev in c.poll(&third) {
            let ts = t0.elapsed().as_secs_f32();
            match ev {
                ot_core::chat::ClientEvent::Connected => {
                    println!("{ts:>6.1}s [CONNECTED #{ch}]");
                }
                ot_core::chat::ClientEvent::Disconnected(why) => {
                    reconnects += 1;
                    println!("{ts:>6.1}s [DISCONNECTED: {why}]");
                }
                ot_core::chat::ClientEvent::Event(e) => match e {
                    ot_core::chatmsg::ChatEvent::Message(m) => {
                        msgs += 1;
                        for p in &m.parts {
                            if let ot_core::chatmsg::Segment::Emote(em) = p {
                                if em.provider == ot_core::chatmsg::EmoteProvider::Twitch {
                                    tw_emotes += 1;
                                } else {
                                    third_emotes += 1;
                                }
                            }
                        }
                        if msgs <= 25 || m.reply.is_some() || m.is_action || m.bits.is_some() {
                            let badges = if m.badges.is_empty() {
                                String::new()
                            } else {
                                format!("[{}] ", m.badges.iter().map(|b| b.key()).collect::<Vec<_>>().join(","))
                            };
                            let reply = m
                                .reply
                                .as_ref()
                                .map(|r| format!("(reply @{}: {}) ", r.parent_display_name, r.parent_msg_body.chars().take(30).collect::<String>()))
                                .unwrap_or_default();
                            let bits = m.bits.map(|b| format!(" [bits:{b}]")).unwrap_or_default();
                            let sep = if m.is_action { " * " } else { ": " };
                            println!("{ts:>6.1}s {badges}{reply}{}({}){sep}{}{bits}", m.shown_name, m.color, fmt_segments(&m.parts));
                        }
                    }
                    ot_core::chatmsg::ChatEvent::UserNotice(u) => {
                        sys_events += 1;
                        let extra = if u.parts.is_empty() { String::new() } else { format!(" | {}", fmt_segments(&u.parts)) };
                        println!("{ts:>6.1}s [USERNOTICE {:?}] {}{extra}", u.kind, fmt_segments(&u.notice_parts));
                    }
                    ot_core::chatmsg::ChatEvent::ClearChat(cc) => {
                        sys_events += 1;
                        println!(
                            "{ts:>6.1}s [CLEARCHAT] {}",
                            if cc.status_text.is_empty() { "chat cleared" } else { &cc.status_text }
                        );
                    }
                    ot_core::chatmsg::ChatEvent::ClearMsg(cm) => {
                        sys_events += 1;
                        println!("{ts:>6.1}s [CLEARMSG] deleted {} ({})", cm.target_msg_id, cm.login);
                    }
                    ot_core::chatmsg::ChatEvent::RoomState(rs) => {
                        sys_events += 1;
                        println!(
                            "{ts:>6.1}s [ROOMSTATE] slow={:?} sub_only={:?} emote_only={:?} followers_only={:?}",
                            rs.slow, rs.subs_only, rs.emote_only, rs.followers_only
                        );
                    }
                    ot_core::chatmsg::ChatEvent::Notice(n) => {
                        sys_events += 1;
                        println!("{ts:>6.1}s [NOTICE {:?}] {}", n.msg_id, n.message);
                    }
                    ot_core::chatmsg::ChatEvent::Reconnect => {
                        sys_events += 1;
                        println!("{ts:>6.1}s [RECONNECT requested by server]");
                    }
                    _ => {}
                },
            }
        }
    }
    println!(
        "{msgs} messages, {tw_emotes} Twitch emotes, {third_emotes} 7TV/BTTV/FFZ emotes, {sys_events} system events, {reconnects} disconnects in {secs} s"
    );
    Ok(())
}

fn cmd_favorites(tw: &Twitch, args: &[String]) -> Result<()> {
    let raw = args.get(1).context("favorites <login1,login2,...>")?;
    let logins: Vec<String> = raw
        .split(',')
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .collect();
    anyhow::ensure!(!logins.is_empty(), "favorites <login1,login2,...>");
    let favs = ot_core::favorites::resolve_logins(&tw, &logins)?;
    let states = ot_core::favorites::fetch_feed(&tw, &favs)?;
    for shelf in ot_core::favorites::favorite_shelves(&favs, &states) {
        println!("# {} ({})", shelf.title, shelf.items.len());
        for item in &shelf.items {
            match item {
                ot_core::favorites::FeedItem::Stream(s) => {
                    let game = s.game.as_ref().map(|g| g.display_name.as_str()).unwrap_or("");
                    println!(
                        "{:20} LIVE {:>7}v  {:24} | {}",
                        s.channel.login,
                        s.viewers,
                        game.chars().take(24).collect::<String>(),
                        s.title.chars().take(55).collect::<String>()
                    );
                }
                ot_core::favorites::FeedItem::Channel(c) => {
                    let status = if c.live { "LIVE" } else { "offline" };
                    let game = c.last_game.as_ref().map(|g| g.display_name.as_str()).unwrap_or("");
                    let last = c.last_live.as_deref().map(|t| t.get(..10).unwrap_or(t)).unwrap_or("");
                    println!("{:20} {:7}  {:10}  {}", c.channel.login, status, last, game);
                }
                ot_core::favorites::FeedItem::Video(v) => {
                    println!(
                        "{}  {:18} {:>7}  {}  {} | {}",
                        v.id,
                        v.channel_login,
                        fmt_dur(v.length_seconds),
                        v.published_at.get(..10).unwrap_or(&v.published_at),
                        v.game,
                        v.title.chars().take(50).collect::<String>()
                    );
                }
            }
        }
    }
    let mut latest_feed = ot_core::favorites::LatestFeed::new();
    latest_feed.seed(&favs, &states);
    let latest = latest_feed.latest();
    println!("# Latest Broadcasts ({}{})", latest.videos.len(), if latest.more { "+" } else { "" });
    for v in &latest.videos {
        println!(
            "{}  {:18} {:>7}  {:>8}v  {}  {} | {}",
            v.id,
            v.channel_login,
            fmt_dur(v.length_seconds),
            v.views,
            v.published_at.get(..10).unwrap_or(&v.published_at),
            v.game,
            v.title.chars().take(50).collect::<String>()
        );
    }
    Ok(())
}

fn cmd_history(args: &[String]) -> Result<()> {
    let dir = args.get(1).context("history <dir>")?;
    let hist = ot_core::history::WatchHistory::load(std::path::Path::new(dir));
    println!("# Watch History ({})", hist.len());
    for w in hist.items() {
        if let Some(v) = &w.video {
            println!(
                "at={}  vod   {:18} {} {:>7}  {} | {}",
                w.at,
                w.channel.login,
                v.id,
                fmt_dur(v.length_seconds),
                v.game,
                v.title.chars().take(50).collect::<String>()
            );
        } else {
            let rec = w.recording.as_ref().map(|r| format!(" rec={}", r.id)).unwrap_or_default();
            println!("at={}  live  {:18} ({}){rec}", w.at, w.channel.login, w.channel.display_name);
        }
    }
    Ok(())
}
