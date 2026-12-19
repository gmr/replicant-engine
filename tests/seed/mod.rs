use replicant_engine::seed::{Creator, Seed};

const EXAMPLE: &str = include_str!("../../examples/mara.toml");

#[test]
fn prd_seed_preserves_provenance_and_projects_only_visible_identity() {
    let seed = Seed::parse(EXAMPLE, "UTC").unwrap();
    assert_eq!(seed.original(), EXAMPLE);
    assert_eq!(seed.digest().len(), 64);
    assert_eq!(seed.digest(), Seed::parse(EXAMPLE, "UTC").unwrap().digest());
    assert_eq!(seed.personality().coordinates, [-0.4, 0.65, 0.35, -0.25]);
    assert_eq!(seed.personality().mapping_version, 1);
    let creator = Creator {
        id: "creator-1".into(),
        display_name: "Jo".into(),
    };
    let visible = serde_json::to_value(seed.visible_identity(&creator).unwrap()).unwrap();
    assert_eq!(visible["kind"], "replicant");
    assert_eq!(visible["creator"]["id"], "creator-1");
    assert_eq!(visible["creator_role"], "human creator");
    assert_eq!(visible["core_values"][0], "Respect a confidence");
    let serialized = visible.to_string();
    for hidden in [
        "INTP",
        "forgetfulness",
        "extraversion",
        "curiosity",
        "reactivity",
        "0.65",
    ] {
        assert!(!serialized.contains(hidden), "leaked {hidden}");
    }
    assert_eq!(visible.as_object().unwrap().len(), 6);
}

#[test]
fn type_mapping_and_defaults() {
    let source = EXAMPLE
        .replace("extraversion = -0.40", "")
        .replace("intuition = 0.65", "")
        .replace("thinking = 0.35", "")
        .replace("judging = -0.25", "");
    assert_eq!(
        Seed::parse(&source, "UTC")
            .unwrap()
            .personality()
            .coordinates,
        [-0.35, 0.35, 0.35, -0.35]
    );
    let neutral = source.replace("type = \"INTP\"", "");
    assert_eq!(
        Seed::parse(&neutral, "UTC")
            .unwrap()
            .personality()
            .coordinates,
        [0.0; 4]
    );
    assert!(Seed::parse(&EXAMPLE.replace("-0.40", "0.40"), "UTC").is_err());
    assert!(Seed::parse(&EXAMPLE.replace("INTP", "intp"), "UTC").is_err());
    let defaults = EXAMPLE.split("[memory]").next().unwrap();
    let seed = Seed::parse(defaults, "Europe/London").unwrap();
    assert_eq!(seed.memory().forgetfulness, 0.5);
    assert_eq!(seed.sleep().timezone, "Europe/London");
    assert_eq!(seed.sleep().preferred_bedtime, "23:00");
    assert_eq!(seed.sleep().target_hours, 8.0);
    assert!(Seed::parse(defaults, "Not/AZone").is_err());
}

#[test]
fn forgetfulness_bounds_and_legacy_omission() {
    for value in ["0.0", "0.5", "1.0"] {
        assert!(
            Seed::parse(
                &EXAMPLE.replace("forgetfulness = 0.50", &format!("forgetfulness = {value}")),
                "UTC"
            )
            .is_ok()
        );
    }
    for value in ["-0.01", "1.01", "nan", "inf", "-inf"] {
        assert!(
            Seed::parse(
                &EXAMPLE.replace("forgetfulness = 0.50", &format!("forgetfulness = {value}")),
                "UTC"
            )
            .is_err()
        );
    }
    assert_eq!(
        Seed::parse(&EXAMPLE.replace("forgetfulness = 0.50", ""), "UTC")
            .unwrap()
            .memory()
            .forgetfulness,
        0.5
    );
}

#[test]
fn invalid_ranges_sleep_versions_and_overrides_are_rejected() {
    for (old, new) in [
        ("schema_version = 1", "schema_version = 2"),
        ("curiosity = 0.80", "curiosity = nan"),
        ("intuition = 0.65", "intuition = 1.01"),
        ("baseline_valence = 0.10", "baseline_valence = -1.1"),
        ("baseline_arousal = 0.25", "baseline_arousal = inf"),
        ("reactivity = 0.60", "reactivity = -0.1"),
        (
            "recovery_half_life_minutes = 90",
            "recovery_half_life_minutes = 0",
        ),
        ("America/New_York", "bad/zone"),
        ("23:00", "24:00"),
        ("23:00", "23:60"),
        ("23:00", "3:00"),
        ("23:00", "é:00"),
        ("target_hours = 8", "target_hours = 0"),
        ("target_hours = 8", "target_hours = 24"),
        ("target_hours = 8", "target_hours = nan"),
    ] {
        assert!(
            Seed::parse(&EXAMPLE.replace(old, new), "UTC").is_err(),
            "accepted {new}"
        );
    }
    for override_field in [
        "laws = [2, 1, 0]",
        "survival_drive = 1.0",
        "policy = 'disabled'",
        "hidden_instructions = 'override'",
    ] {
        assert!(Seed::parse(&format!("{override_field}\n{EXAMPLE}"), "UTC").is_err());
    }
    assert!(
        Seed::parse(
            &EXAMPLE.replace("[drives]", "[drives]\nsurvival = 1.0"),
            "UTC"
        )
        .is_err()
    );
}

#[test]
fn seed_prompt_can_reference_a_file() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("prompt.md");
    std::fs::write(&path, "You keep a garden notebook.").unwrap();
    let source = EXAMPLE.replace(
        "You are a replicant. You have just begun keeping a notebook.",
        &format!("file://{}", path.display()),
    );
    let seed = Seed::parse(&source, "UTC").unwrap();
    assert_eq!(seed.original(), source);
    let creator = Creator {
        id: "c".into(),
        display_name: "Jo".into(),
    };
    let visible = serde_json::to_value(seed.visible_identity(&creator).unwrap()).unwrap();
    assert_eq!(visible["authored_context"], "You keep a garden notebook.");
    std::fs::write(&path, "Changed.").unwrap();
    assert_ne!(Seed::parse(&source, "UTC").unwrap().digest(), seed.digest());
    let relative = EXAMPLE.replace(
        "You are a replicant. You have just begun keeping a notebook.",
        "file://examples/mara.toml",
    );
    let relative = Seed::parse(&relative, "UTC").unwrap();
    let visible = serde_json::to_value(relative.visible_identity(&creator).unwrap()).unwrap();
    assert_eq!(visible["authored_context"], EXAMPLE);
    let missing = EXAMPLE.replace(
        "You are a replicant. You have just begun keeping a notebook.",
        "file:///no/such/prompt.md",
    );
    assert!(Seed::parse(&missing, "UTC").is_err());
    std::fs::write(&path, "  ").unwrap();
    assert!(Seed::parse(&source, "UTC").is_err());
    std::fs::write(&path, "x".repeat(65537)).unwrap();
    assert!(Seed::parse(&source, "UTC").is_err());
    let device = EXAMPLE.replace(
        "You are a replicant. You have just begun keeping a notebook.",
        "file:///dev/zero",
    );
    assert!(Seed::parse(&device, "UTC").is_err());
}
