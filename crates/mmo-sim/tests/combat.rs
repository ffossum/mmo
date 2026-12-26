use bevy::app::ScheduleRunnerPlugin;
use bevy::prelude::*;
use bevy::time::TimeUpdateStrategy;
use mmo_protocol::{
    AbilityId, ActionErrorKind, ActiveTelegraph, CombatCooldowns, CombatVitals, EntityId, Faction,
    GCD_TICKS, MELEE_CLEAVE_HALF_ANGLE_RAD, TelegraphShape,
};
use mmo_sim::{
    DEFAULT_WORLD_SEED, MmoSimPlugin, ProjectileStepOutcome, SIM_DT, SpatialQuery, UnitHitbox,
    resolve_ground_aoe_hits, resolve_melee_cleave_hits, resolve_telegraph_hits,
    step_projectile_segment, validate_ability_start, world_static_filter,
};

#[test]
fn melee_cleave_hits_multiple_hostiles_inside_arc_and_ignores_rear_or_allies() {
    let caster_pos = Vec3::new(0.0, 1.0, 0.0);
    let aim_yaw = 0.0; // Facing -Z

    let targets = vec![
        // In front, within 3.8m -> HIT
        UnitHitbox {
            entity_id: EntityId(10),
            position: Vec3::new(-1.2, 1.0, -2.5),
            faction: Faction::HostileNpc,
            alive: true,
        },
        // In front right, within 3.8m -> HIT
        UnitHitbox {
            entity_id: EntityId(11),
            position: Vec3::new(1.5, 1.0, -2.2),
            faction: Faction::TrainingDummy,
            alive: true,
        },
        // Behind caster -> MISS
        UnitHitbox {
            entity_id: EntityId(12),
            position: Vec3::new(0.0, 1.0, 2.0),
            faction: Faction::HostileNpc,
            alive: true,
        },
        // Friendly player in front -> IGNORE
        UnitHitbox {
            entity_id: EntityId(13),
            position: Vec3::new(0.0, 1.0, -2.0),
            faction: Faction::Player,
            alive: true,
        },
        // Out of melee reach -> MISS
        UnitHitbox {
            entity_id: EntityId(14),
            position: Vec3::new(0.0, 1.0, -7.0),
            faction: Faction::HostileNpc,
            alive: true,
        },
    ];

    let hits = resolve_melee_cleave_hits(
        caster_pos,
        aim_yaw,
        AbilityId::Strike.spec().range,
        MELEE_CLEAVE_HALF_ANGLE_RAD,
        EntityId(1),
        Faction::Player,
        &targets,
    );
    assert_eq!(hits, vec![EntityId(10), EntityId(11)]);
}

#[test]
fn ground_aoe_damages_hostiles_and_heal_ring_heals_allies_including_self() {
    let center = Vec3::new(5.0, 0.0, -5.0);
    let targets = vec![
        UnitHitbox {
            entity_id: EntityId(1), // Caster standing inside own Heal Ring
            position: Vec3::new(4.0, 1.0, -4.5),
            faction: Faction::Player,
            alive: true,
        },
        UnitHitbox {
            entity_id: EntityId(2), // Friendly ally inside ring
            position: Vec3::new(6.5, 1.0, -5.5),
            faction: Faction::Player,
            alive: true,
        },
        UnitHitbox {
            entity_id: EntityId(10), // Hostile inside ring
            position: Vec3::new(5.0, 1.0, -3.0),
            faction: Faction::HostileNpc,
            alive: true,
        },
        UnitHitbox {
            entity_id: EntityId(11), // Hostile outside ring
            position: Vec3::new(15.0, 1.0, -5.0),
            faction: Faction::HostileNpc,
            alive: true,
        },
    ];

    let heal_hits =
        resolve_ground_aoe_hits(center, 4.5, true, EntityId(1), Faction::Player, &targets);
    assert_eq!(heal_hits, vec![EntityId(1), EntityId(2)]);

    let dmg_hits =
        resolve_ground_aoe_hits(center, 5.0, false, EntityId(1), Faction::Player, &targets);
    assert_eq!(dmg_hits, vec![EntityId(10)]);
}

#[test]
fn ability_validation_enforces_gcd_cooldown_and_mana() {
    let vitals = CombatVitals::player_default();
    let cd = CombatCooldowns::default();

    assert_eq!(
        validate_ability_start(AbilityId::Fireball, vitals, cd, false),
        Ok(())
    );
    assert_eq!(
        validate_ability_start(AbilityId::Fireball, vitals, cd, true),
        Err(ActionErrorKind::AlreadyCasting)
    );
    assert_eq!(
        validate_ability_start(
            AbilityId::Fireball,
            vitals,
            CombatCooldowns {
                gcd_remaining_ticks: GCD_TICKS,
                ..Default::default()
            },
            false,
        ),
        Err(ActionErrorKind::OnGcd)
    );
    assert_eq!(
        validate_ability_start(
            AbilityId::Fireball,
            CombatVitals { mana: 5, ..vitals },
            cd,
            false,
        ),
        Err(ActionErrorKind::NotEnoughMana)
    );
}

#[test]
fn projectile_swept_collision_hits_hostile_capsule_and_stops_at_plaza_wall() {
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
    struct ProjectileChecks {
        hit_enemy: bool,
        missed_wide: bool,
        blocked_by_wall: bool,
    }
    app.init_resource::<ProjectileChecks>();
    app.add_systems(
        Update,
        |sq: SpatialQuery, mut out: ResMut<ProjectileChecks>| {
            let filter = world_static_filter();
            let enemy = vec![UnitHitbox {
                entity_id: EntityId(50),
                position: Vec3::new(0.0, 1.0, -3.0),
                faction: Faction::HostileNpc,
                alive: true,
            }];

            // 1. Fast bolt aimed straight at enemy (travels 1.2m/tick -> swept segment hits capsule!).
            let direct = step_projectile_segment(
                Vec3::new(0.0, 1.1, -2.3),
                Vec3::new(0.0, 0.0, -36.0),
                SIM_DT,
                0.30,
                EntityId(1),
                Faction::Player,
                &enemy,
                &sq,
                &filter,
            );
            out.hit_enemy = matches!(
                direct,
                ProjectileStepOutcome::HitUnit {
                    unit_id: EntityId(50),
                    ..
                }
            );

            // 2. Bolt aimed 3m wide to the right misses cleanly.
            let wide = step_projectile_segment(
                Vec3::new(3.0, 1.1, -2.3),
                Vec3::new(0.0, 0.0, -36.0),
                SIM_DT,
                0.30,
                EntityId(1),
                Faction::Player,
                &enemy,
                &sq,
                &filter,
            );
            out.missed_wide = matches!(wide, ProjectileStepOutcome::InFlight(_));

            // 3. Bolt aimed into east static plaza wall (x = 8..10) hits world geometry.
            let wall = step_projectile_segment(
                Vec3::new(7.4, 1.2, 0.0),
                Vec3::new(36.0, 0.0, 0.0),
                SIM_DT,
                0.30,
                EntityId(1),
                Faction::Player,
                &[],
                &sq,
                &filter,
            );
            out.blocked_by_wall = matches!(wall, ProjectileStepOutcome::HitWorld(_));
        },
    );
    app.update();

    let res = app.world().resource::<ProjectileChecks>();
    assert!(res.hit_enemy, "direct skillshot should hit enemy capsule");
    assert!(res.missed_wide, "wide skillshot should stay in flight");
    assert!(
        res.blocked_by_wall,
        "skillshot fired into east plaza wall should collide with world geometry"
    );
}

#[test]
fn enemy_telegraph_cone_and_circle_resolve_hits_and_allow_sidestepping() {
    let npc_origin = Vec3::new(0.0, 1.0, 0.0);
    let players = vec![
        // Inside frontal cone (-Z) & circle
        UnitHitbox {
            entity_id: EntityId(1),
            position: Vec3::new(0.2, 1.0, -2.5),
            faction: Faction::Player,
            alive: true,
        },
        // Sidestepped cleanly behind/outside cone, still inside circle
        UnitHitbox {
            entity_id: EntityId(2),
            position: Vec3::new(0.0, 1.0, 2.2),
            faction: Faction::Player,
            alive: true,
        },
        // Walked cleanly outside both cone and circle
        UnitHitbox {
            entity_id: EntityId(3),
            position: Vec3::new(5.5, 1.0, 0.0),
            faction: Faction::Player,
            alive: true,
        },
    ];

    let cone = ActiveTelegraph {
        shape: TelegraphShape::Cone {
            range: 3.8,
            half_angle_rad: 50.0_f32.to_radians(),
        },
        origin: npc_origin,
        yaw: 0.0,
        elapsed_ticks: 18,
        total_ticks: 18,
    };
    assert_eq!(
        resolve_telegraph_hits(&cone, EntityId(100), Faction::HostileNpc, &players),
        vec![EntityId(1)]
    );

    let circle = ActiveTelegraph {
        shape: TelegraphShape::Circle { radius: 3.4 },
        origin: npc_origin,
        yaw: 0.0,
        elapsed_ticks: 24,
        total_ticks: 24,
    };
    assert_eq!(
        resolve_telegraph_hits(&circle, EntityId(100), Faction::HostileNpc, &players),
        vec![EntityId(1), EntityId(2)]
    );
}
