//! In-memory player character registry keyed by stable `CharacterId` with `ZoneId` and
//! `OwnershipEpoch` fencing boundaries (ADR-017).
//!
//! Designed as a direct, cleanly serializable predecessor to Phase 8's `mmo-storage` traits
//! (`InMemoryStore` + `PostgresStore`) so gameplay systems never key durable player state on
//! ephemeral Netcode `ClientId` or Bevy `Entity` handles.

use std::collections::HashMap;

use bevy::prelude::*;
use mmo_protocol::{
    CharacterId, CharacterState, CombatVitals, OwnershipEpoch, PlayerAppearance, ZoneId,
};
use serde::{Deserialize, Serialize};
use thiserror::Error;

/// Server-only component linking a spawned player ECS entity to its stable `CharacterId`,
/// authoritative `ZoneId`, and monotonic `OwnershipEpoch` fencing token.
#[derive(Component, Debug, Clone, Copy, PartialEq, Eq)]
pub struct ActiveCharacterIdentity {
    pub character_id: CharacterId,
    pub zone_id: ZoneId,
    pub ownership_epoch: OwnershipEpoch,
}

/// Serializable character state snapshot keyed by `CharacterId` (maps 1:1 to Phase 8 `mmo-storage`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CharacterSnapshot {
    pub character_id: CharacterId,
    pub zone_id: ZoneId,
    pub ownership_epoch: OwnershipEpoch,
    pub display_name: String,
    pub archetype: String,
    pub color_rgba: [f32; 4],
    pub position: Vec3,
    pub yaw: f32,
    pub hp: u32,
    pub max_hp: u32,
    pub mana: u32,
    pub max_mana: u32,
    pub alive: bool,
}

impl CharacterSnapshot {
    /// Converts a persisted snapshot into an initial `CharacterState` for spawning/reconnecting.
    ///
    /// Deliberately starts with `grounded: false` so `mmo-sim`'s idle physics sleep does not skip
    /// the first spatial ground check: on tick 1, characters on static ground immediately settle
    /// to `grounded: true`, characters over a docked transport attach to it, and characters at an
    /// unsupported position immediately fall under gravity instead of hanging in mid-air.
    #[must_use]
    pub fn to_character_state(&self) -> CharacterState {
        CharacterState {
            position: self.position,
            velocity: Vec3::ZERO,
            yaw: self.yaw,
            grounded: false,
            standing_on: None,
            transport_local_pos: Vec3::ZERO,
            transport_local_yaw: 0.0,
        }
    }

    #[must_use]
    pub fn to_appearance(&self) -> PlayerAppearance {
        PlayerAppearance {
            display_name: self.display_name.clone(),
            archetype: self.archetype.clone(),
            color_rgba: self.color_rgba,
        }
    }

    #[must_use]
    pub fn to_vitals(&self) -> CombatVitals {
        CombatVitals {
            hp: self.hp.min(self.max_hp),
            max_hp: self.max_hp,
            mana: self.mana.min(self.max_mana),
            max_mana: self.max_mana,
            alive: self.alive,
            in_combat: false,
        }
    }
}

/// Error returned when a stale server/session attempts to save character state with an outdated
/// `OwnershipEpoch` fencing token.
#[derive(Debug, Error, Clone, Copy, PartialEq, Eq)]
pub enum OwnershipSaveError {
    #[error("character {character_id} does not exist in registry")]
    NotFound { character_id: CharacterId },
    #[error("stale ownership epoch for {character_id}: expected {expected}, provided {provided}")]
    StaleEpoch {
        character_id: CharacterId,
        expected: OwnershipEpoch,
        provided: OwnershipEpoch,
    },
}

/// Authoritative in-memory character store keyed by `CharacterId` (replaced by `mmo-storage` in Phase 8).
#[derive(Resource, Debug, Default)]
pub struct InMemoryCharacterRegistry {
    characters: HashMap<CharacterId, CharacterSnapshot>,
}

impl InMemoryCharacterRegistry {
    /// Claims authoritative ownership of `character_id` for `zone_id`, incrementing its monotonic
    /// `OwnershipEpoch` (starting at `epoch#1` for brand-new characters) so any prior session's
    /// writes are fenced out.
    pub fn claim_or_create(
        &mut self,
        character_id: CharacterId,
        zone_id: ZoneId,
        default_spawn: CharacterState,
        default_appearance: PlayerAppearance,
        default_vitals: CombatVitals,
    ) -> CharacterSnapshot {
        match self.characters.get_mut(&character_id) {
            Some(existing) => {
                existing.zone_id = zone_id;
                existing.ownership_epoch = existing.ownership_epoch.next();
                if !existing.alive {
                    // Respawn cleanly at default spawn if disconnected while dead.
                    existing.position = default_spawn.position;
                    existing.yaw = default_spawn.yaw;
                    existing.hp = existing.max_hp;
                    existing.mana = existing.max_mana;
                    existing.alive = true;
                }
                existing.clone()
            }
            None => {
                let created = CharacterSnapshot {
                    character_id,
                    zone_id,
                    ownership_epoch: OwnershipEpoch::new(1),
                    display_name: default_appearance.display_name,
                    archetype: default_appearance.archetype,
                    color_rgba: default_appearance.color_rgba,
                    position: default_spawn.position,
                    yaw: default_spawn.yaw,
                    hp: default_vitals.hp,
                    max_hp: default_vitals.max_hp,
                    mana: default_vitals.mana,
                    max_mana: default_vitals.max_mana,
                    alive: default_vitals.alive,
                };
                self.characters.insert(character_id, created.clone());
                created
            }
        }
    }

    /// Saves updated character state only if `snapshot.ownership_epoch` matches the currently
    /// authoritative epoch (mirrors Phase 8's SQL `WHERE id = $1 AND ownership_epoch = $2`).
    pub fn save_fenced(&mut self, snapshot: CharacterSnapshot) -> Result<(), OwnershipSaveError> {
        let Some(stored) = self.characters.get_mut(&snapshot.character_id) else {
            return Err(OwnershipSaveError::NotFound {
                character_id: snapshot.character_id,
            });
        };
        if stored.ownership_epoch != snapshot.ownership_epoch {
            return Err(OwnershipSaveError::StaleEpoch {
                character_id: snapshot.character_id,
                expected: stored.ownership_epoch,
                provided: snapshot.ownership_epoch,
            });
        }
        *stored = snapshot;
        Ok(())
    }

    #[must_use]
    pub fn get(&self, character_id: CharacterId) -> Option<&CharacterSnapshot> {
        self.characters.get(&character_id)
    }
}

type DirtyCharacterItem<'a> = (
    &'a ActiveCharacterIdentity,
    &'a CharacterState,
    &'a PlayerAppearance,
    &'a CombatVitals,
);

type DirtyCharacterFilter = Or<(
    Changed<CharacterState>,
    Changed<PlayerAppearance>,
    Changed<CombatVitals>,
)>;

/// Synchronizes mutated active player state into `InMemoryCharacterRegistry` with `OwnershipEpoch`
/// fencing. Relies on `set_if_neq` change-detection hygiene so idle players do zero work.
pub(crate) fn sync_active_character_snapshots(
    mut registry: ResMut<InMemoryCharacterRegistry>,
    query: Query<DirtyCharacterItem<'_>, DirtyCharacterFilter>,
) {
    for (identity, state, appearance, vitals) in &query {
        // Safe logout fallback (ADR-021): only persist world position when firmly grounded on
        // static world geometry. While riding a moving transport OR airborne (e.g. jumping on a
        // cruising ship), preserve the character's last safe static ground position.
        let (safe_position, safe_yaw) = if (!state.grounded || state.standing_on.is_some())
            && let Some(prev) = registry.get(identity.character_id)
        {
            (prev.position, prev.yaw)
        } else {
            (state.position, state.yaw)
        };

        let snapshot = CharacterSnapshot {
            character_id: identity.character_id,
            zone_id: identity.zone_id,
            ownership_epoch: identity.ownership_epoch,
            display_name: appearance.display_name.clone(),
            archetype: appearance.archetype.clone(),
            color_rgba: appearance.color_rgba,
            position: safe_position,
            yaw: safe_yaw,
            hp: vitals.hp,
            max_hp: vitals.max_hp,
            mana: vitals.mana,
            max_mana: vitals.max_mana,
            alive: vitals.alive,
        };
        if let Err(err) = registry.save_fenced(snapshot) {
            tracing::warn!(%err, "rejected stale character snapshot sync");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn claim_increments_ownership_epoch_and_fences_stale_saves() {
        let mut registry = InMemoryCharacterRegistry::default();
        let char_id = CharacterId::new(42);
        let zone_id = ZoneId::new(1);
        let spawn = CharacterState::standing_at(1.0, 0.0, 2.0, 0.5);
        let appearance = PlayerAppearance {
            display_name: "Arthas".to_string(),
            archetype: "player_capsule".to_string(),
            color_rgba: [0.2, 0.5, 0.9, 1.0],
        };
        let vitals = CombatVitals::player_default();

        // First claim -> epoch#1
        let mut first =
            registry.claim_or_create(char_id, zone_id, spawn, appearance.clone(), vitals);
        assert_eq!(first.ownership_epoch, OwnershipEpoch::new(1));

        // Valid save at epoch#1 persists moved position & HP.
        first.position = Vec3::new(10.0, 0.9, -25.0);
        first.hp = 65;
        registry.save_fenced(first.clone()).expect("epoch#1 save");

        // Second claim (reconnect or handoff) -> epoch#2 with restored state!
        let second = registry.claim_or_create(char_id, ZoneId::new(2), spawn, appearance, vitals);
        assert_eq!(second.ownership_epoch, OwnershipEpoch::new(2));
        assert_eq!(second.zone_id, ZoneId::new(2));
        assert_eq!(second.position, Vec3::new(10.0, 0.9, -25.0));
        assert_eq!(second.hp, 65);

        // Stale writer still holding epoch#1 MUST be rejected!
        let mut stale = first;
        stale.position = Vec3::ZERO;
        let err = registry
            .save_fenced(stale)
            .expect_err("stale epoch#1 write must fail");
        assert_eq!(
            err,
            OwnershipSaveError::StaleEpoch {
                character_id: char_id,
                expected: OwnershipEpoch::new(2),
                provided: OwnershipEpoch::new(1),
            }
        );

        // Authoritative snapshot remains untouched at epoch#2.
        let stored = registry.get(char_id).unwrap();
        assert_eq!(stored.position, Vec3::new(10.0, 0.9, -25.0));
        assert_eq!(stored.ownership_epoch, OwnershipEpoch::new(2));
    }

    #[test]
    fn safe_logout_fallback_preserves_last_static_ground_position_while_on_transport() {
        let mut app = App::new();
        app.init_resource::<InMemoryCharacterRegistry>()
            .add_systems(Update, sync_active_character_snapshots);

        let char_id = CharacterId::new(77);
        let zone_id = ZoneId::new(1);
        let safe_spawn = CharacterState::standing_at(-1.0, 0.30, 14.5, 0.5);
        let appearance = PlayerAppearance::default();
        let vitals = CombatVitals::player_default();

        let snap = app
            .world_mut()
            .resource_mut::<InMemoryCharacterRegistry>()
            .claim_or_create(char_id, zone_id, safe_spawn, appearance.clone(), vitals);

        // Character is now riding transport #2 high in the air with modified HP.
        let mut mid_voyage = CharacterState::standing_at(20.0, 6.8, 28.0, 1.2);
        mid_voyage.standing_on = Some(mmo_protocol::TransportId::new(2));
        mid_voyage.transport_local_pos = Vec3::new(0.0, 0.92, 0.0);

        let mut damaged_vitals = vitals;
        damaged_vitals.hp = 60;

        let entity = app
            .world_mut()
            .spawn((
                ActiveCharacterIdentity {
                    character_id: snap.character_id,
                    zone_id: snap.zone_id,
                    ownership_epoch: snap.ownership_epoch,
                },
                mid_voyage,
                appearance,
                damaged_vitals,
            ))
            .id();

        app.update();

        let stored = app
            .world()
            .resource::<InMemoryCharacterRegistry>()
            .get(char_id)
            .expect("snapshot stored");
        assert_eq!(
            stored.position, safe_spawn.position,
            "mid-voyage transport world position must NOT overwrite last safe static position"
        );
        assert_eq!(
            stored.hp, 60,
            "vitals changes should still persist while standing on a transport"
        );

        // Jumping mid-voyage (`grounded = false, standing_on = None`) must also preserve the safe position.
        app.world_mut().entity_mut(entity).insert(CharacterState {
            position: Vec3::new(20.0, 9.5, 28.0),
            velocity: Vec3::new(0.0, 5.0, 0.0),
            yaw: 1.2,
            grounded: false,
            standing_on: None,
            transport_local_pos: Vec3::ZERO,
            transport_local_yaw: 0.0,
        });
        app.update();

        let stored_after_jump = app
            .world()
            .resource::<InMemoryCharacterRegistry>()
            .get(char_id)
            .expect("snapshot stored");
        assert_eq!(
            stored_after_jump.position, safe_spawn.position,
            "airborne mid-jump position must NOT overwrite last safe static position"
        );
    }
}
