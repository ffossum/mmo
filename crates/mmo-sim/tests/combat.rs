use bevy::app::ScheduleRunnerPlugin;
use bevy::prelude::*;
use bevy::time::TimeUpdateStrategy;
use mmo_protocol::{
    AbilityId, ActionErrorKind, CombatCooldowns, CombatVitals, EntityId, FACING_HALF_ANGLE_RAD,
    Faction, GCD_TICKS, TAB_TARGET_MAX_RANGE,
};
use mmo_sim::{
    CasterSnapshot, DEFAULT_WORLD_SEED, MmoSimPlugin, SpatialQuery, TabTargetCandidate,
    TargetSnapshot, has_line_of_sight, is_facing_target, resolve_ability_target,
    select_next_tab_target, validate_ability_start, world_static_filter, yaw_toward,
};

#[test]
fn tab_targeting_prioritizes_front_cone_and_cycles_nearest_first() {
    let viewer_pos = Vec3::ZERO;
    let viewer_yaw = 0.0; // Facing -Z

    let candidates = vec![
        // Behind viewer, very close (should be ignored while front targets exist)
        TabTargetCandidate {
            entity_id: EntityId(1),
            position: Vec3::new(0.0, 0.0, 4.0),
            faction: Faction::HostileNpc,
            alive: true,
        },
        // Friendly player in front (must never be tab-targeted)
        TabTargetCandidate {
            entity_id: EntityId(2),
            position: Vec3::new(0.0, 0.0, -3.0),
            faction: Faction::Player,
            alive: true,
        },
        // Dead hostile in front (must be ignored)
        TabTargetCandidate {
            entity_id: EntityId(3),
            position: Vec3::new(0.0, 0.0, -5.0),
            faction: Faction::HostileNpc,
            alive: false,
        },
        // Hostile front farther
        TabTargetCandidate {
            entity_id: EntityId(10),
            position: Vec3::new(2.0, 0.0, -18.0),
            faction: Faction::HostileNpc,
            alive: true,
        },
        // Hostile front closer
        TabTargetCandidate {
            entity_id: EntityId(11),
            position: Vec3::new(-1.0, 0.0, -8.0),
            faction: Faction::TrainingDummy,
            alive: true,
        },
    ];

    let first = select_next_tab_target(
        viewer_pos,
        viewer_yaw,
        Faction::Player,
        None,
        &candidates,
        TAB_TARGET_MAX_RANGE,
    );
    assert_eq!(first, Some(EntityId(11)));

    let second = select_next_tab_target(
        viewer_pos,
        viewer_yaw,
        Faction::Player,
        first,
        &candidates,
        TAB_TARGET_MAX_RANGE,
    );
    assert_eq!(second, Some(EntityId(10)));

    // Wraps cleanly back to nearest front hostile
    let third = select_next_tab_target(
        viewer_pos,
        viewer_yaw,
        Faction::Player,
        second,
        &candidates,
        TAB_TARGET_MAX_RANGE,
    );
    assert_eq!(third, Some(EntityId(11)));

    // Facing +Z (yaw = PI) falls back to the hostile behind original facing.
    let rear = select_next_tab_target(
        viewer_pos,
        std::f32::consts::PI,
        Faction::Player,
        None,
        &candidates,
        TAB_TARGET_MAX_RANGE,
    );
    assert_eq!(rear, Some(EntityId(1)));
}

#[test]
fn ability_validation_enforces_gcd_cooldown_mana_range_facing_and_los() {
    let base_caster = CasterSnapshot {
        entity_id: EntityId(100),
        position: Vec3::new(0.0, 1.0, 0.0),
        yaw: 0.0, // facing -Z
        faction: Faction::Player,
        vitals: CombatVitals::player_default(),
        cooldowns: CombatCooldowns::default(),
        is_casting: false,
    };
    let target_in_front = TargetSnapshot {
        entity_id: EntityId(200),
        position: Vec3::new(0.0, 1.0, -10.0),
        faction: Faction::HostileNpc,
        alive: true,
    };

    // Valid Fireball cast
    assert_eq!(
        validate_ability_start(
            AbilityId::Fireball,
            &base_caster,
            Some(&target_in_front),
            || true
        ),
        Ok(Some(EntityId(200)))
    );

    // Out of LoS rejected
    assert_eq!(
        validate_ability_start(
            AbilityId::Fireball,
            &base_caster,
            Some(&target_in_front),
            || false
        ),
        Err(ActionErrorKind::OutOfLineOfSight)
    );

    // GCD rejected
    let on_gcd = CasterSnapshot {
        cooldowns: CombatCooldowns {
            gcd_remaining_ticks: GCD_TICKS,
            ..Default::default()
        },
        ..base_caster
    };
    assert_eq!(
        validate_ability_start(AbilityId::Fireball, &on_gcd, Some(&target_in_front), || {
            true
        }),
        Err(ActionErrorKind::OnGcd)
    );

    // Out of mana rejected
    let oom = CasterSnapshot {
        vitals: CombatVitals {
            mana: 5,
            ..base_caster.vitals
        },
        ..base_caster
    };
    assert_eq!(
        validate_ability_start(AbilityId::Fireball, &oom, Some(&target_in_front), || true),
        Err(ActionErrorKind::NotEnoughMana)
    );

    // Melee Strike out of range at 10m
    assert_eq!(
        validate_ability_start(
            AbilityId::Strike,
            &base_caster,
            Some(&target_in_front),
            || true
        ),
        Err(ActionErrorKind::OutOfRange)
    );

    // Facing away rejected on instant directional spells (Smite) and on cast completion (Fireball),
    // while starting a casted Fireball is allowed because casting auto-faces the target.
    let target_behind = TargetSnapshot {
        position: Vec3::new(0.0, 1.0, 10.0),
        ..target_in_front
    };
    assert_eq!(
        validate_ability_start(AbilityId::Smite, &base_caster, Some(&target_behind), || {
            true
        }),
        Err(ActionErrorKind::NotFacing)
    );
    assert_eq!(
        validate_ability_start(
            AbilityId::Fireball,
            &base_caster,
            Some(&target_behind),
            || true
        ),
        Ok(Some(EntityId(200)))
    );
    assert_eq!(
        mmo_sim::validate_cast_completion(
            AbilityId::Fireball,
            &base_caster,
            Some(&target_behind),
            || true
        ),
        Err(ActionErrorKind::NotFacing)
    );

    // yaw_toward turns caster directly onto target_behind so facing passes
    let turned_yaw = yaw_toward(base_caster.position, target_behind.position).unwrap();
    assert!(is_facing_target(
        base_caster.position,
        turned_yaw,
        target_behind.position,
        FACING_HALF_ANGLE_RAD
    ));
}

#[test]
fn lesser_heal_auto_self_casts_when_untargeted_or_targeting_hostile() {
    let caster = CasterSnapshot {
        entity_id: EntityId(100),
        position: Vec3::ZERO,
        yaw: 0.0,
        faction: Faction::Player,
        vitals: CombatVitals::player_default(),
        cooldowns: CombatCooldowns::default(),
        is_casting: false,
    };
    let hostile = TargetSnapshot {
        entity_id: EntityId(200),
        position: Vec3::new(0.0, 0.0, -5.0),
        faction: Faction::HostileNpc,
        alive: true,
    };
    let ally = TargetSnapshot {
        entity_id: EntityId(101),
        position: Vec3::new(0.0, 0.0, -5.0),
        faction: Faction::Player,
        alive: true,
    };

    assert_eq!(
        resolve_ability_target(AbilityId::LesserHeal, &caster, None),
        Ok(Some(EntityId(100)))
    );
    assert_eq!(
        resolve_ability_target(AbilityId::LesserHeal, &caster, Some(&hostile)),
        Ok(Some(EntityId(100)))
    );
    assert_eq!(
        resolve_ability_target(AbilityId::LesserHeal, &caster, Some(&ally)),
        Ok(Some(EntityId(101)))
    );
}

#[test]
fn line_of_sight_is_blocked_by_plaza_wall_and_clear_in_open_plaza() {
    let mut app = App::new();
    app.add_plugins((
        MinimalPlugins.set(ScheduleRunnerPlugin::run_once()),
        MmoSimPlugin {
            world_seed: DEFAULT_WORLD_SEED,
        },
    ));
    let fixed_step = app.world().resource::<Time<Fixed>>().timestep();
    app.insert_resource(TimeUpdateStrategy::ManualDuration(fixed_step));
    app.finish();
    app.cleanup();
    app.update();
    app.update();

    #[derive(Resource, Default)]
    struct LosResults {
        open_clear: bool,
        wall_blocked: bool,
    }
    app.init_resource::<LosResults>();
    app.add_systems(Update, |sq: SpatialQuery, mut out: ResMut<LosResults>| {
        let filter = world_static_filter();
        // Open central plaza: (0, 1, 0) -> (-3.5, 1, -6.5) has clear LoS.
        out.open_clear = has_line_of_sight(
            Vec3::new(0.0, 1.0, 0.0),
            Vec3::new(-3.5, 1.0, -6.5),
            &sq,
            &filter,
        );
        // East blocking wall sits at x = 8..10, z = -4..4, y = 0..4 -> blocks (5, 1, 0) -> (13, 1, 0).
        out.wall_blocked = !has_line_of_sight(
            Vec3::new(5.0, 1.0, 0.0),
            Vec3::new(13.0, 1.0, 0.0),
            &sq,
            &filter,
        );
    });
    app.update();

    let res = app.world().resource::<LosResults>();
    assert!(res.open_clear, "open plaza should have unobstructed LoS");
    assert!(
        res.wall_blocked,
        "east static plaza wall should block spell LoS"
    );
}
