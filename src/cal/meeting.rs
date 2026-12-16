//! Video-meeting links in calendar events (Zoom, Teams, Meet, Webex, …):
//! finding the join link among an invite's many links, and opening it in the
//! meeting's own app when that is installed.

use super::Event;
use crate::util;

#[derive(Clone, Debug, PartialEq)]
pub struct Meeting {
    /// "Zoom", "Teams", "Google Meet", …
    pub service: &'static str,
    /// The https join link (Safe Links and similar wrappers removed).
    pub url: String,
}

/// The event's join link: its URL field first, then the location, then the notes.
pub fn find(e: &Event) -> Option<Meeting> {
    [e.url.as_str(), e.location.as_str(), e.notes.as_str()].into_iter().find_map(find_in)
}

/// The first meeting join link in `text`.
pub fn find_in(text: &str) -> Option<Meeting> {
    util::find_urls(text).into_iter().find_map(|(s, e)| {
        let url = util::link_target(&text[s..e]);
        service(&url).map(|service| Meeting { service, url })
    })
}

/// Which service a link joins, if it is a meeting link (not just any link
/// to the service's site, like Zoom's "find your local number").
pub fn service(url: &str) -> Option<&'static str> {
    let rest = url.strip_prefix("https://").or_else(|| url.strip_prefix("http://"))?;
    let (host, path) = rest.split_at(rest.find(['/', '?', '#']).unwrap_or(rest.len()));
    let host = host.to_ascii_lowercase();
    let path = path.to_ascii_lowercase();
    let on = |d: &str| host == d || host.ends_with(&format!(".{d}"));
    let any = |ps: &[&str]| ps.iter().any(|p| path.starts_with(p));
    if on("zoom.us") || on("zoomgov.com") {
        return any(&["/j/", "/w/", "/my/", "/s/", "/wc/join/"]).then_some("Zoom");
    }
    if on("teams.microsoft.com") || on("teams.live.com") {
        return any(&["/l/meetup-join/", "/meet/", "/l/meet/"]).then_some("Teams");
    }
    if host == "meet.google.com" {
        return (path.len() > 1 && !path.starts_with("/_")).then_some("Google Meet");
    }
    if on("webex.com") {
        return (any(&["/meet/", "/join/", "/wbxmjs/joinservice/", "/webappng/sites/"]) || path.contains("j.php")).then_some("Webex");
    }
    let simple = [
        ("chime.aws", "Chime"),
        ("meet.goto.com", "GoTo"),
        ("global.gotomeeting.com", "GoTo"),
        ("app.gotomeeting.com", "GoTo"),
        ("whereby.com", "Whereby"),
        ("meet.jit.si", "Jitsi"),
        ("bluejeans.com", "BlueJeans"),
        ("facetime.apple.com", "FaceTime"),
        ("app.slack.com", "Slack"),
        ("discord.gg", "Discord"),
    ];
    for (d, name) in simple {
        if on(d) && path.len() > 1 && (name != "Slack" || path.contains("huddle")) {
            return Some(name);
        }
    }
    None
}

fn installed(apps: &[&str]) -> Option<String> {
    let home = dirs::home_dir().unwrap_or_default();
    apps.iter().find(|a| ["/Applications".into(), home.join("Applications")].iter().any(|d: &std::path::PathBuf| d.join(format!("{a}.app")).exists())).map(|a| a.to_string())
}

/// The link that opens the meeting straight in its app (no browser tab),
/// and the app's name, when the app is installed.
pub fn app_link(m: &Meeting) -> Option<(String, String)> {
    let rest = m.url.split_once("://")?.1;
    let (host, pq) = rest.split_at(rest.find(['/', '?', '#']).unwrap_or(rest.len()));
    match m.service {
        "Zoom" => {
            let app = installed(&["zoom.us"])?;
            let (path, query) = pq.split_once('?').unwrap_or((pq, ""));
            let id = path.strip_prefix("/j/").or_else(|| path.strip_prefix("/w/"))?.trim_end_matches('/');
            if id.is_empty() || !id.chars().all(|c| c.is_ascii_digit()) {
                return None;
            }
            let mut u = format!("zoommtg://{host}/join?action=join&confno={id}");
            for kv in query.split('&').filter(|kv| kv.starts_with("pwd=") || kv.starts_with("tk=") || kv.starts_with("uname=")) {
                u.push('&');
                u.push_str(kv);
            }
            Some((u, app))
        }
        "Teams" if host.ends_with("teams.microsoft.com") => {
            let app = installed(&["Microsoft Teams", "Microsoft Teams (work or school)", "Microsoft Teams classic"])?;
            Some((format!("msteams:{pq}"), app))
        }
        _ => None,
    }
}

/// How `open` will be called: the app link when `prefer_app` and the app is
/// installed, else the https link (the browser).
pub fn target(m: &Meeting, prefer_app: bool) -> (String, Option<String>) {
    match prefer_app.then(|| app_link(m)).flatten() {
        Some((u, app)) => (u, Some(app)),
        None => (m.url.clone(), None),
    }
}

/// Opens the meeting. Returns what to tell the user.
pub fn join(m: &Meeting, prefer_app: bool) -> anyhow::Result<String> {
    let (u, app) = target(m, prefer_app);
    let place = app.clone().unwrap_or_else(|| "the browser".into());
    if crate::demo::active() {
        return Ok(format!("Would join the {} meeting in {place}: {}", m.service, util::trunc(&u, 60)));
    }
    let ok = std::process::Command::new("open").arg(&u).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null()).status().map(|s| s.success()).unwrap_or(false);
    if !ok && app.is_some() {
        // the app didn't take its link: fall back to the browser
        std::process::Command::new("open").arg(&m.url).status()?;
        return Ok(format!("Joining the {} meeting in the browser", m.service));
    }
    if !ok {
        anyhow::bail!("couldn't open {}", m.url);
    }
    Ok(format!("Joining the {} meeting in {place}", m.service))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn services() {
        assert_eq!(service("https://usf.zoom.us/j/91234567890?pwd=abc"), Some("Zoom"));
        assert_eq!(service("https://zoom.us/u/abc"), None);
        assert_eq!(service("https://teams.microsoft.com/l/meetup-join/19%3ameeting_x%40thread.v2/0?context=%7b%7d"), Some("Teams"));
        assert_eq!(service("https://teams.microsoft.com/meet/2345?p=xyz"), Some("Teams"));
        assert_eq!(service("https://aka.ms/JoinTeamsMeeting"), None);
        assert_eq!(service("https://meet.google.com/abc-defg-hij"), Some("Google Meet"));
        assert_eq!(service("https://usf.webex.com/meet/someone"), Some("Webex"));
        assert_eq!(service("https://example.com/j/1"), None);
    }

    #[test]
    fn picks_join_link() {
        let notes = "Join: <https://nam12.safelinks.protection.outlook.com/?url=https%3A%2F%2Fusf.zoom.us%2Fj%2F955%3Fpwd%3Dq1&data=05>\n\
                     Find your local number: https://usf.zoom.us/u/abc";
        let m = find_in(&format!("Need help? https://aka.ms/JoinTeamsMeeting\n{notes}")).unwrap();
        assert_eq!(m, Meeting { service: "Zoom", url: "https://usf.zoom.us/j/955?pwd=q1".into() });
        let t = "Microsoft Teams meeting\nJoin: https://teams.microsoft.com/l/meetup-join/19%3ameeting_Y%40thread.v2/0?context=%7b%22Tid%22%3a%22t%22%7d\nMeeting ID: 1";
        assert_eq!(find_in(t).unwrap().service, "Teams");
    }

    #[test]
    fn app_links() {
        let m = Meeting { service: "Zoom", url: "https://usf.zoom.us/j/955?pwd=q1&from=addon".into() };
        // only if Zoom is installed on this Mac
        if let Some((u, _)) = app_link(&m) {
            assert_eq!(u, "zoommtg://usf.zoom.us/join?action=join&confno=955&pwd=q1");
        }
        let m = Meeting { service: "Teams", url: "https://teams.microsoft.com/l/meetup-join/19%3am/0?context=%7b%7d".into() };
        if let Some((u, _)) = app_link(&m) {
            assert_eq!(u, "msteams:/l/meetup-join/19%3am/0?context=%7b%7d");
        }
        assert_eq!(target(&m, false).0, m.url);
    }
}
