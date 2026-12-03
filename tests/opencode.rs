use std::fs;
use std::io::Write;
use std::path::Path;
use std::process::{Command, Output, Stdio};

use serde_json::{Value, json};

fn rdd() -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_rdd"));
    command.env("RDD_JOURNAL", "off");
    command
}

fn draw(host: &str, profile: &Path, snapshot: Value) -> Output {
    let mut child = rdd()
        .arg(format!("__{host}-draw"))
        .arg(profile)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    // An invalid profile ends the sampler before it reads the catalog.
    let _ = writeln!(child.stdin.take().unwrap(), "{snapshot}");
    child.wait_with_output().unwrap()
}

fn snapshot(child: bool, retained: Value) -> Value {
    json!({
        "current": {"provider": "fixture", "model": "m1", "efforts": ["max", "low", "thinking"]},
        "models": [
            {"provider": "fixture", "model": "m1", "efforts": ["max", "low", "thinking"]},
            {"provider": "plain", "model": "base", "efforts": []}
        ],
        "elapsed_seconds": 5,
        "retained": retained,
        "child": child
    })
}

fn decision(output: &Output) -> Value {
    assert!(output.status.success(), "{output:?}");
    serde_json::from_slice(&output.stdout).unwrap()
}

#[test]
fn opencode_draws_variants_and_provider_defaults_under_the_profile() {
    let scratch = tempfile::tempdir().unwrap();
    let profile = scratch.path().join("rdd.json");

    // Without a profile, the current model keeps OpenCode's variant order.
    let mut seen = std::collections::BTreeSet::new();
    for _ in 0..40 {
        let value = decision(&draw("opencode", &profile, snapshot(false, Value::Null)));
        assert_eq!(
            (&value["provider"], &value["model"]),
            (&json!("fixture"), &json!("m1"))
        );
        assert_eq!(
            value["dimensions"][0]["labels"],
            json!(["max", "low", "thinking"])
        );
        seen.insert(value["effort"].as_str().unwrap().to_owned());
    }
    assert!(seen.len() > 1);

    // A model without variants runs at its provider default and can be held.
    fs::write(
        &profile,
        r#"{"models":[{"provider":"plain","model":"base"}],"min_interval_seconds":60}"#,
    )
    .unwrap();
    let value = decision(&draw("opencode", &profile, snapshot(false, Value::Null)));
    assert_eq!(
        (&value["model"], &value["effort"]),
        (&json!("base"), &Value::Null)
    );
    let held = json!({"provider": "plain", "model": "base", "effort": null});
    assert_eq!(
        decision(&draw("opencode", &profile, snapshot(false, held))),
        Value::Null
    );
    let stale = json!({"provider": "fixture", "model": "m1", "effort": "low"});
    assert_eq!(
        decision(&draw("opencode", &profile, snapshot(false, stale)))["model"],
        "base"
    );

    // Subagents stay native unless the profile asks for recursive draws.
    assert_eq!(
        decision(&draw("opencode", &profile, snapshot(true, Value::Null))),
        "native"
    );
    fs::write(
        &profile,
        r#"{"models":[{"provider":"fixture","model":"m1","efforts":["thinking"]}],"delegation":"recursive"}"#,
    )
    .unwrap();
    let child = decision(&draw("opencode", &profile, snapshot(true, Value::Null)));
    assert_eq!(child["effort"], "thinking");

    // Pi has no subagent policy, and its thinking levels stay canonical.
    assert_eq!(
        draw("pi", &profile, snapshot(false, Value::Null))
            .status
            .code(),
        Some(2)
    );
}

#[test]
fn opencode_integration_manages_only_its_plugin_file() {
    let scratch = tempfile::tempdir().unwrap();
    let directory = scratch.path().join("opencode config");
    let plugins = directory.join("plugins");
    fs::create_dir_all(&plugins).unwrap();
    fs::write(plugins.join("other.ts"), "other plugin").unwrap();
    fs::write(directory.join("opencode.json"), "{}").unwrap();
    let run = |action: &str| {
        rdd()
            .args(["integrate", "opencode", action, "--config-dir"])
            .arg(&directory)
            .output()
            .unwrap()
    };
    for _ in 0..2 {
        assert!(run("enable").status.success());
    }
    let installed = plugins.join("rdd.ts");
    let source = fs::read_to_string(&installed).unwrap();
    assert!(source.starts_with("// Managed by rdd integrate opencode\n"));
    assert!(source.contains("export default"));
    assert!(source.contains("opencode config"));
    let status = String::from_utf8(run("status").stdout).unwrap();
    assert!(status.contains("installed") && !status.contains("another RDD build"));
    assert!(run("disable").status.success());
    assert!(!installed.exists());
    assert_eq!(fs::read(plugins.join("other.ts")).unwrap(), b"other plugin");
    assert_eq!(fs::read(directory.join("opencode.json")).unwrap(), b"{}");
    // Installation and upgrades keep a manual default. The legacy enable
    // command explicitly opts in to automatic sampling.
    for (action, mode) in [
        ("install", "native until enabled"),
        ("install", "native until enabled"),
        ("enable", "sampling on"),
        ("install", "sampling on"),
    ] {
        let output = run(action);
        assert!(output.status.success(), "{output:?}");
        assert!(String::from_utf8_lossy(&output.stdout).contains(mode));
    }
    let wrong = rdd()
        .args(["integrate", "opencode", "status", "--agent-dir"])
        .arg(&directory)
        .output()
        .unwrap();
    assert_eq!(wrong.status.code(), Some(2));
}

#[test]
fn custom_strategy_decks_deal_without_replacement_per_session() {
    let scratch = tempfile::tempdir().unwrap();
    let profile = scratch.path().join("rdd.json");
    fs::write(
        &profile,
        r#"{"strategies":[
            {"name":"Test first","guidance":"Write a failing test before the change."},
            {"name":"Sketch","guidance":"Outline the design before editing."},
            {"name":"Pair","guidance":"Explain each step as if pairing."}
        ],"strategy_deck":true}"#,
    )
    .unwrap();
    let mut state = json!([]);
    for cycle in 0..3 {
        let mut seen = Vec::new();
        for left in (1..=3).rev() {
            let mut request = snapshot(false, Value::Null);
            request["dealt"] = state.clone();
            let value = decision(&draw("opencode", &profile, request));
            let deck = value["dimensions"]
                .as_array()
                .unwrap()
                .iter()
                .find(|item| item["name"] == "deck")
                .unwrap();
            assert_eq!(
                deck["labels"].as_array().unwrap().len(),
                left,
                "cycle {cycle}"
            );
            assert_eq!(deck["total"], 3);
            let name = value["strategy"].as_str().unwrap().to_owned();
            assert_eq!(
                deck["labels"][deck["selected"].as_u64().unwrap() as usize],
                name
            );
            assert!(!seen.contains(&name));
            assert!(value["guidance"].as_str().unwrap().ends_with('.'));
            seen.push(name);
            state = value["dealt"].clone();
        }
        // The last card empties the deck, so the next draw reshuffles.
        assert_eq!(state, json!([]));
    }

    // Without a deck, dealt cards are ignored and strategies stay independent.
    fs::write(
        &profile,
        r#"{"strategies":[{"name":"Only","guidance":"Do it."}]}"#,
    )
    .unwrap();
    let mut single = snapshot(false, Value::Null);
    single["dealt"] = json!(["Only"]);
    let value = decision(&draw("opencode", &profile, single));
    assert_eq!(value["strategy"], "Only");
    assert!(value.get("dealt").is_none());

    for invalid in [
        r#"{"strategies":[]}"#,
        r#"{"strategies":[{"name":"A","guidance":"x"},{"name":"A","guidance":"y"}]}"#,
        r#"{"strategies":[{"name":"","guidance":"x"}]}"#,
    ] {
        fs::write(&profile, invalid).unwrap();
        assert_eq!(
            draw("pi", &profile, snapshot(false, Value::Null))
                .status
                .code(),
            Some(2),
            "{invalid}"
        );
    }
}

#[test]
fn timed_redraws_are_an_opencode_policy() {
    let scratch = tempfile::tempdir().unwrap();
    let profile = scratch.path().join("rdd.json");
    let value = decision(&draw("opencode", &profile, snapshot(false, Value::Null)));
    assert!(value.get("redraw_after_seconds").is_none());
    fs::write(&profile, r#"{"redraw_after_seconds":90}"#).unwrap();
    let value = decision(&draw("opencode", &profile, snapshot(false, Value::Null)));
    assert_eq!(value["redraw_after_seconds"], 90);
    let pi = draw("pi", &profile, snapshot(false, Value::Null));
    assert_eq!(pi.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&pi.stderr).contains("redraw_after_seconds"));

    let mut interval = snapshot(false, Value::Null);
    interval["interval"] = json!(true);
    assert_eq!(
        decision(&draw("opencode", &profile, interval.clone())),
        "native"
    );
    interval["elapsed_seconds"] = json!(90);
    let value = decision(&draw("opencode", &profile, interval.clone()));
    assert_eq!(value["redraw_after_seconds"], 90);
    fs::write(&profile, "{}").unwrap();
    assert_eq!(decision(&draw("opencode", &profile, interval)), "native");
}

#[test]
fn hosts_keep_their_own_reasoning_identifiers() {
    let scratch = tempfile::tempdir().unwrap();
    let profile = scratch.path().join("rdd.json");
    // A level or variant RDD has never seen stays drawable, in host order.
    let mut catalog = snapshot(false, Value::Null);
    catalog["current"]["efforts"] = json!(["off", "low", "deep-think", "low"]);
    for host in ["pi", "opencode"] {
        let mut seen = std::collections::BTreeSet::new();
        for _ in 0..60 {
            let value = decision(&draw(host, &profile, catalog.clone()));
            let reels = value["dimensions"].as_array().unwrap();
            let effort = reels.iter().find(|item| item["name"] == "effort").unwrap();
            assert_eq!(
                effort["labels"],
                json!(["off", "low", "deep-think"]),
                "{host}"
            );
            seen.insert(value["effort"].as_str().unwrap().to_owned());
        }
        assert!(seen.contains("deep-think"), "{host}");
    }
    // Pi always reports at least one level; an empty list is refused there.
    catalog["current"]["efforts"] = json!([]);
    assert_eq!(draw("pi", &profile, catalog.clone()).status.code(), Some(2));
    assert_eq!(
        decision(&draw("opencode", &profile, catalog))["effort"],
        Value::Null
    );
}

#[test]
fn draws_can_be_held_for_a_number_of_requests_or_a_session() {
    let scratch = tempfile::tempdir().unwrap();
    let profile = scratch.path().join("rdd.json");
    let held = json!({"provider": "fixture", "model": "m1", "effort": "low"});
    let request = |used: u32, retained: &Value| {
        let mut catalog = snapshot(false, retained.clone());
        catalog["elapsed_seconds"] = json!(0);
        catalog["requests_since"] = json!(used);
        catalog
    };
    fs::write(&profile, r#"{"draw_every_requests":2}"#).unwrap();
    // The draw served one request, so the second keeps it and the third draws.
    assert_eq!(
        decision(&draw("opencode", &profile, request(1, &held))),
        Value::Null
    );
    assert_ne!(
        decision(&draw("opencode", &profile, request(2, &held))),
        Value::Null
    );
    fs::write(&profile, r#"{"draw_every_requests":0}"#).unwrap();
    assert_eq!(
        decision(&draw("pi", &profile, request(500, &held))),
        Value::Null
    );
    // A held draw the catalog no longer offers is redrawn regardless.
    let stale = json!({"provider": "fixture", "model": "m1", "effort": "gone"});
    assert_ne!(
        decision(&draw("pi", &profile, request(1, &stale))),
        Value::Null
    );
}

#[test]
fn galton_efforts_use_host_order_for_pi_and_the_profile_order_for_opencode() {
    let scratch = tempfile::tempdir().unwrap();
    let profile = scratch.path().join("rdd.json");
    let mut catalog = snapshot(false, Value::Null);
    catalog["current"]["efforts"] = json!(["off", "low", "medium", "high"]);
    catalog["models"][0]["efforts"] = json!(["off", "low", "medium", "high"]);
    let effort = |value: &Value| {
        value["dimensions"]
            .as_array()
            .unwrap()
            .iter()
            .find(|item| item["name"] == "effort")
            .unwrap()
            .clone()
    };

    // Pi's thinking levels are its own ordered scale.
    std::fs::write(&profile, r#"{"effort_policy":"galton"}"#).unwrap();
    let mut counts = [0u32; 4];
    for _ in 0..400 {
        let value = decision(&draw("pi", &profile, catalog.clone()));
        let reel = effort(&value);
        let path = reel["path"].as_str().unwrap();
        let selected = reel["selected"].as_u64().unwrap() as usize;
        assert_eq!(path.len(), 3);
        assert_eq!(path.matches('R').count(), selected);
        assert_eq!(value["effort_path"], path);
        assert_eq!(value["effort"], reel["labels"][selected]);
        counts[selected] += 1;
    }
    // 1:3:3:1. The middle levels together take three quarters.
    assert!(
        counts[1] + counts[2] > 250 && counts[0] < 90 && counts[3] < 90,
        "{counts:?}"
    );

    // OpenCode variants have no shared order, so the profile must give one.
    std::fs::write(&profile, r#"{"effort_policy":"galton"}"#).unwrap();
    assert_eq!(
        draw("opencode", &profile, catalog.clone()).status.code(),
        Some(2)
    );
    std::fs::write(
        &profile,
        r#"{"effort_policy":"galton","models":[{"provider":"fixture","model":"m1"}]}"#,
    )
    .unwrap();
    assert_eq!(
        draw("opencode", &profile, catalog.clone()).status.code(),
        Some(2)
    );
    std::fs::write(
        &profile,
        r#"{"effort_policy":"galton","models":[
            {"provider":"fixture","model":"m1","efforts":["high","off","medium"]}]}"#,
    )
    .unwrap();
    let value = decision(&draw("opencode", &profile, catalog));
    assert_eq!(effort(&value)["labels"], json!(["high", "off", "medium"]));
}

#[test]
fn held_draws_keep_or_replace_their_strategy_by_policy() {
    let scratch = tempfile::tempdir().unwrap();
    let profile = scratch.path().join("rdd.json");
    let cards = r#""strategies":[{"name":"Tests","guidance":"Write the test first."},
        {"name":"Sketch","guidance":"Sketch the change."}]"#;
    let held = |strategy: Value| {
        let mut catalog = snapshot(false, Value::Null);
        catalog["requests_since"] = json!(1);
        catalog["retained"] =
            json!({"provider":"fixture","model":"m1","effort":"low","strategy":strategy});
        catalog
    };
    for host in ["pi", "opencode"] {
        std::fs::write(&profile, format!(r#"{{"draw_every_requests":0,{cards}}}"#)).unwrap();
        // An extension that does not report its card keeps everything.
        assert_eq!(
            decision(&draw(host, &profile, held(Value::Null))),
            Value::Null
        );
        // The held card comes back with its current guidance, and no new card.
        let kept = decision(&draw(host, &profile, held(json!("Tests"))));
        assert_eq!(
            (&kept["held"], &kept["strategy"], &kept["guidance"]),
            (
                &json!(true),
                &json!("Tests"),
                &json!("Write the test first.")
            )
        );
        assert!(kept.get("dimensions").is_none() && kept.get("model").is_none());
        // A retired card is replaced while the model stays.
        let replaced = decision(&draw(host, &profile, held(json!("Retired"))));
        assert_eq!(replaced["held"], true);
        assert_eq!(replaced["dimensions"][0]["name"], "strategy");

        // The card's age can differ from the held model's age.
        std::fs::write(
            &profile,
            format!(r#"{{"draw_every_requests":0,"strategy_every_requests":2,"strategy_deck":true,{cards}}}"#),
        )
        .unwrap();
        let mut request = held(json!("Tests"));
        request["requests_since"] = json!(7);
        request["strategy_requests_since"] = json!(1);
        request["dealt"] = json!(["Tests"]);
        let kept = decision(&draw(host, &profile, request.clone()));
        assert_eq!(kept["strategy"], "Tests");
        assert!(kept.get("dealt").is_none());
        request["strategy_requests_since"] = json!(2);
        let fresh = decision(&draw(host, &profile, request));
        assert_eq!(fresh["strategy"], "Sketch");
        assert_eq!(fresh["dimensions"][0]["name"], "deck");

        // Every request deals from the deck while the model is held.
        std::fs::write(
            &profile,
            format!(
                r#"{{"draw_every_requests":0,"strategy_draws":"every_request","strategy_deck":true,{cards}}}"#
            ),
        )
        .unwrap();
        let mut catalog = held(json!("Tests"));
        let mut seen = Vec::new();
        for _ in 0..2 {
            let dealt = decision(&draw(host, &profile, catalog.clone()));
            assert_eq!(dealt["held"], true, "{host}");
            assert_eq!(dealt["dimensions"][0]["name"], "deck");
            seen.push(dealt["strategy"].as_str().unwrap().to_owned());
            catalog["dealt"] = dealt["dealt"].clone();
        }
        seen.sort();
        assert_eq!(seen, ["Sketch", "Tests"], "{host}");
    }
}

#[test]
fn held_models_draw_effort_and_strategy_at_different_ages() {
    let scratch = tempfile::tempdir().unwrap();
    let profile = scratch.path().join("rdd.json");
    fs::write(
        &profile,
        r#"{"draw_every_requests":5,"effort_every_requests":2,"strategy_every_requests":3,
        "strategy_deck":true,"strategies":[
        {"name":"First","guidance":"Read."},{"name":"Second","guidance":"Check."}]}"#,
    )
    .unwrap();
    for host in ["pi", "opencode"] {
        let mut request = snapshot(
            false,
            json!({"provider":"fixture","model":"m1","effort":"low","strategy":"First"}),
        );
        request["requests_since"] = json!(2);
        request["effort_requests_since"] = json!(2);
        request["strategy_requests_since"] = json!(2);
        request["dealt"] = json!(["First"]);

        let effort = decision(&draw(host, &profile, request.clone()));
        assert_eq!(effort["held"], true);
        assert_eq!(effort["strategy"], "First");
        assert_eq!(effort["dimensions"][0]["name"], "effort");
        assert!(effort.get("dealt").is_none());

        request["requests_since"] = json!(3);
        request["effort_requests_since"] = json!(1);
        request["strategy_requests_since"] = json!(3);
        let strategy = decision(&draw(host, &profile, request.clone()));
        assert_eq!(strategy["held"], true);
        assert_eq!(strategy["strategy"], "Second");
        assert_eq!(strategy["dimensions"][0]["name"], "deck");
        assert!(strategy.get("effort").is_none());

        request["retained"]["effort"] = json!("removed");
        let replaced = decision(&draw(host, &profile, request.clone()));
        assert_eq!(replaced["held"], true);
        assert_eq!(replaced["dimensions"][0]["name"], "effort");

        request["requests_since"] = json!(5);
        let renewed = decision(&draw(host, &profile, request));
        assert_eq!(renewed["model"], "m1");
        assert_eq!(renewed["strategy"], "Second");
        assert!(renewed.get("effort").is_some());
    }
}

#[test]
fn a_capsule_pool_deals_its_whole_multiset_each_cycle() {
    let scratch = tempfile::tempdir().unwrap();
    let profile = scratch.path().join("rdd.json");
    std::fs::write(
        &profile,
        r#"{"strategy_deck":true,"strategies":[
            {"name":"A","guidance":"Card A.","capsules":3},
            {"name":"B","guidance":"Card B.","capsules":2},
            {"name":"C","guidance":"Card C."}]}"#,
    )
    .unwrap();
    let mut catalog = snapshot(false, Value::Null);
    for _cycle in 0..3 {
        let mut drawn = Vec::new();
        for step in 0..6 {
            let value = decision(&draw("pi", &profile, catalog.clone()));
            let pool = value["dimensions"]
                .as_array()
                .unwrap()
                .iter()
                .find(|item| item["name"] == "pool")
                .unwrap()
                .clone();
            // The recorded weights are the capsules left before this draw.
            let left: u64 = pool["weights"]
                .as_array()
                .unwrap()
                .iter()
                .map(|w| w.as_u64().unwrap())
                .sum();
            assert_eq!(left, 6 - step);
            assert_eq!(pool["total"], 6);
            assert_eq!(
                pool["labels"][pool["selected"].as_u64().unwrap() as usize],
                value["strategy"]
            );
            drawn.push(value["strategy"].as_str().unwrap().to_owned());
            catalog["dealt"] = value["dealt"].clone();
        }
        drawn.sort();
        assert_eq!(drawn, ["A", "A", "A", "B", "B", "C"]);
        assert_eq!(catalog["dealt"], json!([]));
    }
    std::fs::write(
        &profile,
        r#"{"strategies":[{"name":"A","guidance":"x","capsules":13}]}"#,
    )
    .unwrap();
    assert_eq!(
        draw("pi", &profile, snapshot(false, Value::Null))
            .status
            .code(),
        Some(2)
    );
}

#[test]
fn a_held_model_draws_its_effort_for_every_request() {
    let scratch = tempfile::tempdir().unwrap();
    let profile = scratch.path().join("rdd.json");
    let mut catalog = snapshot(false, Value::Null);
    catalog["requests_since"] = json!(1);
    catalog["retained"] = json!({"provider":"fixture","model":"m1","effort":"low","strategy":null});
    for host in ["pi", "opencode"] {
        // OpenCode's variants take the order the profile lists.
        let models = if host == "opencode" {
            r#","models":[{"provider":"fixture","model":"m1","efforts":["max","low","thinking"]}]"#
        } else {
            ""
        };
        std::fs::write(
            &profile,
            format!(
                r#"{{"draw_every_requests":0,"effort_draws":"every_request","effort_policy":"galton"{models}}}"#
            ),
        )
        .unwrap();
        let mut seen = std::collections::BTreeSet::new();
        for _ in 0..40 {
            let value = decision(&draw(host, &profile, catalog.clone()));
            // The model is kept, and no card is drawn: only the effort.
            assert_eq!(value["held"], true, "{host}");
            assert!(value.get("model").is_none() && value.get("strategy").is_none());
            let reel = &value["dimensions"][0];
            assert_eq!(reel["name"], "effort");
            assert_eq!(reel["labels"], json!(["max", "low", "thinking"]));
            let selected = reel["selected"].as_u64().unwrap() as usize;
            assert_eq!(
                reel["path"].as_str().unwrap().matches('R').count(),
                selected
            );
            assert_eq!(value["effort"], reel["labels"][selected]);
            seen.insert(value["effort"].as_str().unwrap().to_owned());
        }
        assert!(seen.len() > 1, "{host}");
    }
}

#[test]
fn a_held_model_survives_the_loss_of_its_previous_effort() {
    let scratch = tempfile::tempdir().unwrap();
    let profile = scratch.path().join("rdd.json");
    std::fs::write(
        &profile,
        r#"{"draw_every_requests":0,"effort_draws":"every_request"}"#,
    )
    .unwrap();
    let mut catalog = snapshot(false, Value::Null);
    catalog["requests_since"] = json!(1);
    // The held effort "deep" is no longer offered; the model still is.
    catalog["retained"] =
        json!({"provider":"fixture","model":"m1","effort":"deep","strategy":null});
    for host in ["pi", "opencode"] {
        let value = decision(&draw(host, &profile, catalog.clone()));
        assert_eq!(value["held"], true, "{host}: {value}");
        assert!(["max", "low", "thinking"].contains(&value["effort"].as_str().unwrap()));
    }
    // Without per-request efforts, a lost effort still ends the hold.
    std::fs::write(&profile, r#"{"draw_every_requests":0}"#).unwrap();
    let value = decision(&draw("pi", &profile, catalog));
    assert!(value.get("held").is_none() && value["model"].is_string());
}

#[test]
fn a_named_profile_is_drawn_from_only_when_it_exists() {
    let scratch = tempfile::tempdir().unwrap();
    let profile = scratch.path().join("rdd.json");
    std::fs::write(
        scratch.path().join("rdd.plain.json"),
        r#"{"models":[{"provider":"fixture","model":"m1","efforts":["thinking"]}]}"#,
    )
    .unwrap();
    let named = |name: &str| {
        let mut child = rdd()
            .args(["__pi-draw"])
            .arg(&profile)
            .args(["--profile", name])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let _ = writeln!(
            child.stdin.take().unwrap(),
            "{}",
            snapshot(false, Value::Null)
        );
        child.wait_with_output().unwrap()
    };
    for _ in 0..10 {
        assert_eq!(decision(&named("plain"))["effort"], "thinking");
    }
    // The default name is the default profile, missing or not.
    let efforts: std::collections::BTreeSet<_> = (0..30)
        .map(|_| {
            decision(&named("default"))["effort"]
                .as_str()
                .unwrap()
                .to_owned()
        })
        .collect();
    assert!(efforts.len() > 1, "{efforts:?}");
    let missing = named("gone");
    assert!(!missing.status.success());
    assert!(String::from_utf8_lossy(&missing.stderr).contains("rdd.gone.json"));
    for bad in ["../x", "Upper", "", "a.b"] {
        assert!(!named(bad).status.success(), "{bad}");
    }
}

#[test]
fn a_model_pool_deals_its_composition_through_the_extension_protocol() {
    let scratch = tempfile::tempdir().unwrap();
    let profile = scratch.path().join("rdd.json");
    std::fs::write(
        &profile,
        r#"{"model_deck":true,"models":[
            {"provider":"fixture","model":"m1","capsules":2},
            {"provider":"plain","model":"base","capsules":1}]}"#,
    )
    .unwrap();
    for _ in 0..20 {
        let mut used = json!([]);
        let mut drawn = Vec::new();
        for step in 0..3 {
            let mut catalog = snapshot(false, Value::Null);
            catalog["models_used"] = used.clone();
            let value = decision(&draw("opencode", &profile, catalog));
            drawn.push(value["model"].as_str().unwrap().to_owned());
            let pool = value["dimensions"]
                .as_array()
                .unwrap()
                .iter()
                .find(|item| item["name"] == "model")
                .unwrap()
                .clone();
            assert_eq!(pool["capsules"], json!([2, 1]), "{value}");
            // The capsules left before this draw, as the observer replays them.
            let left: Vec<u64> = pool["weights"]
                .as_array()
                .unwrap()
                .iter()
                .map(|v| v.as_u64().unwrap())
                .collect();
            assert_eq!(left.iter().sum::<u64>(), 3 - step);
            used = value["models_used"].clone();
        }
        drawn.sort();
        assert_eq!(drawn, ["base", "m1", "m1"]);
        assert_eq!(used, json!([]), "the emptied pool refills");
    }
    // A draw that was never applied leaves the pool as it was: the
    // extension simply sends the earlier list again.
    let mut catalog = snapshot(false, Value::Null);
    catalog["models_used"] = json!(["plain/base"]);
    for _ in 0..10 {
        assert_eq!(
            decision(&draw("opencode", &profile, catalog.clone()))["model"],
            "m1"
        );
    }
    // Independent weights record the weights and keep no pool state.
    std::fs::write(
        &profile,
        r#"{"models":[{"provider":"fixture","model":"m1","capsules":3},{"provider":"plain","model":"base"}]}"#,
    )
    .unwrap();
    let value = decision(&draw("opencode", &profile, snapshot(false, Value::Null)));
    let model = value["dimensions"]
        .as_array()
        .unwrap()
        .iter()
        .find(|item| item["name"] == "model")
        .unwrap();
    assert_eq!(model["weights"], json!([3, 1]));
    assert!(model.get("capsules").is_none_or(Value::is_null) && value.get("models_used").is_none());
    for bad in [
        r#"{"model_deck":true}"#,
        r#"{"models":[{"provider":"a","model":"b","capsules":0}]}"#,
    ] {
        std::fs::write(&profile, bad).unwrap();
        assert!(
            !draw("opencode", &profile, snapshot(false, Value::Null))
                .status
                .success(),
            "{bad}"
        );
    }
}

#[test]
fn a_walk_steps_one_level_from_the_retained_effort_held_or_not() {
    let scratch = tempfile::tempdir().unwrap();
    let profile = scratch.path().join("rdd.json");
    let models =
        r#""models":[{"provider":"fixture","model":"m1","efforts":["low","thinking","max"]}]"#;
    for host in ["pi", "opencode"] {
        // Pi keeps its own order of thinking levels; OpenCode takes the
        // order the profile lists.
        let order = if host == "pi" {
            ["max", "low", "thinking"]
        } else {
            ["low", "thinking", "max"]
        };
        let labels = json!(order);
        for (rules, held) in [
            (
                r#""draw_every_requests":0,"effort_draws":"every_request","#,
                true,
            ),
            ("", false),
        ] {
            std::fs::write(
                &profile,
                format!(r#"{{{rules}"effort_policy":"walk",{models}}}"#),
            )
            .unwrap();
            for (from, previous) in order.iter().enumerate() {
                let mut catalog = snapshot(false, Value::Null);
                catalog["requests_since"] = json!(1);
                catalog["retained"] =
                    json!({"provider":"fixture","model":"m1","effort":previous,"strategy":null});
                let mut seen = std::collections::BTreeSet::new();
                for _ in 0..30 {
                    let value = decision(&draw(host, &profile, catalog.clone()));
                    assert_eq!(value.get("held").is_some(), held, "{host}: {value}");
                    let reel = value["dimensions"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .find(|item| item["name"] == "effort")
                        .unwrap()
                        .clone();
                    assert_eq!(reel["labels"], labels, "{host}");
                    assert_eq!(reel["from"], json!(from), "{host}");
                    let selected = reel["selected"].as_u64().unwrap() as usize;
                    let up = reel["path"] == "R";
                    assert!(up || reel["path"] == "L");
                    let expected = if up {
                        (from + 1).min(2)
                    } else {
                        from.saturating_sub(1)
                    };
                    assert_eq!(selected, expected, "{host}: {value}");
                    assert_eq!(value["effort"], labels[selected]);
                    seen.insert(selected);
                }
                assert_eq!(seen.len(), 2, "{host} from {previous}: {seen:?}");
            }
        }
        // A previous effort the model no longer offers starts afresh.
        let mut catalog = snapshot(false, Value::Null);
        catalog["retained"] =
            json!({"provider":"fixture","model":"m1","effort":"gone","strategy":null});
        let value = decision(&draw(host, &profile, catalog));
        let reel = value["dimensions"]
            .as_array()
            .unwrap()
            .iter()
            .find(|item| item["name"] == "effort")
            .unwrap()
            .clone();
        assert!(
            reel.get("from").is_none() && reel.get("path").is_none(),
            "{host}: {value}"
        );
    }
    // OpenCode variants need an explicit order for a walk.
    std::fs::write(&profile, r#"{"effort_policy":"walk"}"#).unwrap();
    let output = draw("opencode", &profile, snapshot(false, Value::Null));
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("effort_policy walk"));
}

#[test]
fn a_renewal_gate_keeps_or_redraws_a_lapsed_draw_and_records_its_face() {
    let scratch = tempfile::tempdir().unwrap();
    let profile = scratch.path().join("rdd.json");
    let models =
        r#""models":[{"provider":"fixture","model":"m1","efforts":["max","low","thinking"]}]"#;
    let mut catalog = snapshot(false, Value::Null);
    catalog["requests_since"] = json!(1);
    catalog["retained"] = json!({"provider":"fixture","model":"m1","effort":"low","strategy":null});
    for host in ["pi", "opencode"] {
        std::fs::write(&profile, format!(r#"{{"redraw_chance":40,{models}}}"#)).unwrap();
        let (mut kept, mut redrawn) = (0, 0);
        for _ in 0..80 {
            let value = decision(&draw(host, &profile, catalog.clone()));
            let gate = &value["dimensions"][0];
            assert_eq!(gate["name"], "renewal", "{host}: {value}");
            assert_eq!(gate["labels"], json!(["keep", "redraw"]));
            assert_eq!(gate["weights"], json!([60, 40]));
            let face = gate["roll"].as_u64().unwrap();
            assert!((1..=100).contains(&face));
            // The face decides: at most 40 redraws.
            assert_eq!(gate["selected"], json!(u64::from(face <= 40)));
            if face <= 40 {
                assert!(
                    value.get("held").is_none() && value["model"] == "m1",
                    "{value}"
                );
                redrawn += 1;
            } else {
                assert_eq!(value["held"], true, "{value}");
                kept += 1;
            }
        }
        assert!(
            kept > 20 && redrawn > 10,
            "{host}: kept {kept}, redrawn {redrawn}"
        );
        // A first draw and a draw still within its fixed hold meet no gate.
        let first = decision(&draw(host, &profile, snapshot(false, Value::Null)));
        assert!(
            first["dimensions"]
                .as_array()
                .unwrap()
                .iter()
                .all(|d| d["name"] != "renewal")
        );
        std::fs::write(
            &profile,
            format!(r#"{{"redraw_chance":40,"draw_every_requests":3,{models}}}"#),
        )
        .unwrap();
        assert!(decision(&draw(host, &profile, catalog.clone())).is_null());
    }
    for bad in [
        r#"{"redraw_chance":0}"#,
        r#"{"redraw_chance":100}"#,
        r#"{"redraw_chance":30,"draw_every_requests":0}"#,
    ] {
        std::fs::write(&profile, bad).unwrap();
        assert!(
            !draw("pi", &profile, snapshot(false, Value::Null))
                .status
                .success(),
            "{bad}"
        );
    }
}
