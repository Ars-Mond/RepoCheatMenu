//! Typed views over game classes from `Assembly-CSharp`.
//!
//! Field offsets, static field addresses and compiled methods are resolved by name at startup through [`resolve_all`], which keeps the bindings working across game updates as long as the names stay the same.

use super::binding::{call_thunk, mono_class};
use super::unity::{
    self, CallResult, Camera, GameObject, PhotonView, Quaternion, Transform, Vector2, Vector3,
    require,
};
use crate::mono::{ANY, MethodQuery::Params, MonoBool, MonoError, ObjPtr};

const ASM: &std::ffi::CStr = c"Assembly-CSharp";

mono_class! {
    /// `PrefabRef`: a lazily loaded prefab reference.
    pub(crate) struct PrefabRef in prefab_ref = (ASM, c"", c"PrefabRef") {
        field prefab_name: ObjPtr = c"prefabName";
        field resource_path: ObjPtr = c"resourcePath";
        method get_prefab = (c"get_Prefab", Params(0));
    }
}

mono_class! {
    /// `PlayerAvatar`: the root component of every player, local or remote.
    pub(crate) struct PlayerAvatar in player_avatar = (ASM, c"", c"PlayerAvatar") {
        field player_health: PlayerHealth = c"playerHealth";
        field is_local: MonoBool = c"isLocal";
        field dead_set: MonoBool = c"deadSet";
        field player_death_head: PlayerDeathHead = c"playerDeathHead";
        field phys_grabber: PhysGrabber = c"physGrabber";
        field voice_chat: PlayerVoiceChat = c"voiceChat";
        field tumble: PlayerTumble = c"tumble";
        field is_crouching: MonoBool = c"isCrouching";
        field is_disabled: MonoBool = c"isDisabled";
        field spectate_point: Transform = c"spectatePoint";
        field map_tool_controller: MapToolController = c"mapToolController";
        field player_transform: Transform = c"playerTransform";
        field player_avatar_visuals: PlayerAvatarVisuals = c"playerAvatarVisuals";
        field voice_chat_fetched: MonoBool = c"voiceChatFetched";
        field steam_id: ObjPtr = c"steamID";
        field local_camera: PlayerLocalCamera = c"localCamera";
        static instance: PlayerAvatar = c"instance";
        method player_death = (c"PlayerDeath", ANY);
        method revive = (c"Revive", ANY);
    }
}

mono_class! {
    /// `PlayerHealth`: health state of a player.
    pub(crate) struct PlayerHealth in player_health = (ASM, c"", c"PlayerHealth") {
        field health: i32 = c"health";
        field max_health: i32 = c"maxHealth";
        field renderers: ObjPtr = c"renderers";
        method hurt = (c"Hurt", ANY);
        method heal_other = (c"HealOther", ANY);
    }
}

mono_class! {
    /// `PlayerVoiceChat`.
    pub(crate) struct PlayerVoiceChat in player_voice_chat = (ASM, c"", c"PlayerVoiceChat") {
        field in_lobby_mixer: MonoBool = c"inLobbyMixer";
        method toggle_mixer = (c"ToggleMixer", ANY);
    }
}

mono_class! {
    /// `PlayerController`: movement and stamina of the local player.
    pub(crate) struct PlayerController in player_controller = (ASM, c"", c"PlayerController") {
        field energy_current: f32 = c"EnergyCurrent";
        field energy_start: f32 = c"EnergyStart";
        field move_speed: f32 = c"MoveSpeed";
        field sprint_speed: f32 = c"SprintSpeed";
        field crouch_speed: f32 = c"CrouchSpeed";
        field jump_extra: i32 = c"JumpExtra";
        method fixed_update = (c"FixedUpdate", Params(0));
        method update = (c"Update", Params(0));
    }
}

mono_class! {
    /// `PlayerTumble`: ragdoll ("tumble") state of a player.
    pub(crate) struct PlayerTumble in player_tumble = (ASM, c"", c"PlayerTumble") {
        field player_avatar: PlayerAvatar = c"playerAvatar";
        method tumble_request = (c"TumbleRequest", ANY);
    }
}

mono_class! {
    /// `FlashlightController`: the head flashlight of a player.
    pub(crate) struct FlashlightController in flashlight_controller = (ASM, c"", c"FlashlightController") {
        field spotlight: unity::Light = c"spotlight";
        method update = (c"Update", Params(0));
    }
}

mono_class! {
    /// `ItemToggle`: the "use" switch of an item.
    pub(crate) struct ItemToggle in item_toggle = (ASM, c"", c"ItemToggle") {
        field toggle_state: MonoBool = c"toggleState";
        field photon_view: PhotonView = c"photonView";
        method toggle_item = (c"ToggleItem", ANY);
    }
}

mono_class! {
    /// `ItemAttributes`.
    pub(crate) struct ItemAttributes in item_attributes = (ASM, c"", c"ItemAttributes") {
        field item_asset_name: ObjPtr = c"itemAssetName";
        field item: Item = c"item";
        field phys_grab_object: PhysGrabObject = c"physGrabObject";
        field shop_item: MonoBool = c"shopItem";
        field value: i32 = c"value";
        field instance_name: ObjPtr = c"instanceName";
        method value_discount = (c"ValueDiscount", Params(2));
    }
}

mono_class! {
    /// `ItemEquippable`: the part of an item that lets it go into an inventory slot.
    pub(crate) struct ItemEquippable in item_equippable = (ASM, c"", c"ItemEquippable") {
        method request_equip = (c"RequestEquip", Params(2));
    }
}

mono_class! {
    /// `Inventory`: the inventory slots of the local player, which the HUD slots register with by index.
    pub(crate) struct Inventory in inventory = (ASM, c"", c"Inventory") {
        field inventory_spots: ObjPtr = c"inventorySpots";
        static instance: Inventory = c"instance";
    }
}

mono_class! {
    /// `InventorySpot`: one inventory slot of the HUD, a `SemiUI` element.
    pub(crate) struct InventorySpot in inventory_spot = (ASM, c"", c"InventorySpot") {
        field inventory_spot_index: i32 = c"inventorySpotIndex";
        field show_position: Vector2 = c"showPosition";
        field hide_position: Vector2 = c"hidePosition";
        field original_scale: Vector3 = c"originalScale";
        method get_current_item = (c"get_CurrentItem", Params(0));
        method handle_input = (c"HandleInput", Params(0));
    }
}

mono_class! {
    /// `BatteryVisualLogic`: the battery bars of an item, shown in its inventory slot.
    pub(crate) struct BatteryVisualLogic in battery_visual_logic = (ASM, c"", c"BatteryVisualLogic") {
        field bars: ObjPtr = c"bars";
        field battery_bar_container: Transform = c"batteryBarContainer";
        field target_scale_original: f32 = c"targetScaleOriginal";
        field target_position_original: Vector3 = c"targetPositionOriginal";
    }
}

mono_class! {
    /// `InventoryUI`: the HUD row of inventory slots, laid out around a center from the slots found when it wakes up.
    pub(crate) struct InventoryUi in inventory_ui = (ASM, c"", c"InventoryUI") {
        field inventory_spots: ObjPtr = c"inventorySpots";
        field binding_font_sizes: ObjPtr = c"bindingFontSizes";
        field no_item_font_sizes: ObjPtr = c"noItemFontSizes";
        field slot_positions_x: ObjPtr = c"slotPositionsX";
        field slot_center_x: f32 = c"slotCenterX";
        static instance: InventoryUi = c"instance";
        method layout_setup = (c"LayoutSetup", Params(0));
    }
}

mono_class! {
    /// `InputGlyphText`: a text whose template tags, such as `[inventory1]`, show the bound keys.
    pub(crate) struct InputGlyphText in input_glyph_text = (ASM, c"", c"InputGlyphText") {
        field template: ObjPtr = c"template";
        method set_template = (c"SetTemplate", Params(1));
    }
}

mono_class! {
    /// `InputManager`: the game's input, which ignores gameplay keys while movement input is off, for example while the chat is open.
    pub(crate) struct InputManager in input_manager = (ASM, c"", c"InputManager") {
        field disable_movement_timer: f32 = c"disableMovementTimer";
        static instance: InputManager = c"instance";
    }
}

mono_class! {
    /// `ShopKeeperItemReaction`: remembers how the shop keeper reacted to an item.
    pub(crate) struct ShopKeeperItemReaction in shop_keeper_item_reaction = (ASM, c"", c"ShopKeeperItemReaction") {
        method get_or_add = (c"GetOrAdd", Params(1));
        method discount_set = (c"DiscountSet", Params(0));
    }
}

mono_class! {
    /// `WorldSpaceUIParent`: floating texts in the world, such as lost value.
    pub(crate) struct WorldSpaceUIParent in world_space_ui_parent = (ASM, c"", c"WorldSpaceUIParent") {
        static instance: WorldSpaceUIParent = c"instance";
        method value_lost_create = (c"ValueLostCreate", Params(3));
    }
}

mono_class! {
    /// `WorldSpaceUIValueLost.Style`: how a floating value text looks.
    pub(crate) struct ValueLostStyle in value_lost_style = (ASM, c"", c"WorldSpaceUIValueLost/Style") {
        literal discount = c"Discount";
    }
}

mono_class! {
    /// `ItemManager`: the items of the run, including those lying in the level.
    pub(crate) struct ItemManager in item_manager = (ASM, c"", c"ItemManager") {
        field spawned_items: ObjPtr = c"spawnedItems";
        static instance: ItemManager = c"instance";
    }
}

mono_class! {
    /// `ItemUpgrade`: a purchasable player upgrade.
    pub(crate) struct ItemUpgrade in item_upgrade = (ASM, c"", c"ItemUpgrade") {
        field item_toggle: ItemToggle = c"itemToggle";
        field item_attributes: ItemAttributes = c"itemAttributes";
        field photon_view: PhotonView = c"photonView";
        method update = (c"Update", Params(0));
    }
}

mono_class! {
    /// `ItemHealthPack`: a medkit.
    pub(crate) struct ItemHealthPack in item_health_pack = (ASM, c"", c"ItemHealthPack") {
        field item_toggle: ItemToggle = c"itemToggle";
        field photon_view: PhotonView = c"photonView";
        field item_attributes: ItemAttributes = c"itemAttributes";
        method update = (c"Update", Params(0));
    }
}

mono_class! {
    /// `SemiFunc`: static helpers of the game.
    pub(crate) struct SemiFunc in semi_func = (ASM, c"", c"SemiFunc") {
        method main_camera = (c"MainCamera", Params(0));
        method is_master_client_or_singleplayer = (c"IsMasterClientOrSingleplayer", Params(0));
        method is_multiplayer = (c"IsMultiplayer", Params(0));
        method is_master_client = (c"IsMasterClient", Params(0));
        method photon_view_id_player_avatar_local = (c"PhotonViewIDPlayerAvatarLocal", Params(0));
        method layer_mask_get_vision_obstruct = (c"LayerMaskGetVisionObstruct", Params(0));
        method player_get_name = (c"PlayerGetName", Params(1));
        method run_is_level = (c"RunIsLevel", Params(0));
        method run_is_shop = (c"RunIsShop", Params(0));
    }
}

mono_class! {
    /// `ValuableDirector.CosmeticWorldObjectDebug`: how the director spawns cosmetic boxes.
    pub(crate) struct CosmeticBoxDebug in cosmetic_box_debug = (ASM, c"", c"ValuableDirector/CosmeticWorldObjectDebug") {
        literal normal = c"Normal";
        literal all = c"All";
    }
}

mono_class! {
    /// `PhysGrabObject`: a physics object that players can grab.
    pub(crate) struct PhysGrabObject in phys_grab_object = (ASM, c"", c"PhysGrabObject") {
        field grabbed_local: MonoBool = c"grabbedLocal";
        field center_point: Vector3 = c"centerPoint";
        field bounding_box: Vector3 = c"boundingBox";
        field mid_point: Vector3 = c"midPoint";
        field impact_detector: PhysGrabObjectImpactDetector = c"impactDetector";
        field grabbed: MonoBool = c"grabbed";
        field rb: ObjPtr = c"rb";
        field player_grabbing: ObjPtr = c"playerGrabbing";
        field mass_original: f32 = c"massOriginal";
        method physics_grabbing_manipulation = (c"PhysicsGrabbingManipulation", Params(0));
        method teleport = (c"Teleport", Params(2));
    }
}

mono_class! {
    /// `PhysGrabber`: the grab beam of a player.
    pub(crate) struct PhysGrabber in phys_grabber = (ASM, c"", c"PhysGrabber") {
        field grab_range: f32 = c"grabRange";
        field grab_strength: f32 = c"grabStrength";
        field grabbed: MonoBool = c"grabbed";
        field grabbed_phys_grab_object: PhysGrabObject = c"grabbedPhysGrabObject";
        field is_rotating: MonoBool = c"isRotating";
        field player_avatar: PlayerAvatar = c"playerAvatar";
        field phys_rotation: Quaternion = c"physRotation";
        field camera_relative_grabbed_forward: Vector3 = c"cameraRelativeGrabbedForward";
        field camera_relative_grabbed_up: Vector3 = c"cameraRelativeGrabbedUp";
        field mouse_turning_velocity: Vector3 = c"mouseTurningVelocity";
        field is_rotating_timer: f32 = c"isRotatingTimer";
        field grabbed_object_transform: Transform = c"grabbedObjectTransform";
        field turn_grid_rotation: Quaternion = c"turnGridRotation";
        field object_turning_object: PhysGrabObject = c"objectTurningObject";
        field phys_rotating_timer: f32 = c"physRotatingTimer";
        static instance: PhysGrabber = c"instance";
        method phys_grab_logic = (c"PhysGrabLogic", Params(0));
        method gamepad_melee_rotation_get = (c"GamepadMeleeRotationGet", Params(0));
        method ray_check = (c"RayCheck", Params(1));
        method phys_grab_over_charge = (c"PhysGrabOverCharge", ANY);
    }
}

mono_class! {
    /// `LevelValuables`: valuable prefab lists of a level preset, grouped by size.
    pub(crate) struct LevelValuables in level_valuables = (ASM, c"", c"LevelValuables") {
        field tiny: ObjPtr = c"tiny";
        field small: ObjPtr = c"small";
        field medium: ObjPtr = c"medium";
        field big: ObjPtr = c"big";
        field wide: ObjPtr = c"wide";
        field tall: ObjPtr = c"tall";
        field very_tall: ObjPtr = c"veryTall";
    }
}

mono_class! {
    /// `Level`: level description.
    pub(crate) struct Level in level = (ASM, c"", c"Level") {
        field narrative_name: ObjPtr = c"NarrativeName";
        field valuable_presets: ObjPtr = c"ValuablePresets";
    }
}

mono_class! {
    /// `RunManager`: state of the current run.
    pub(crate) struct RunManager in run_manager = (ASM, c"", c"RunManager") {
        field levels: ObjPtr = c"levels";
        field level_current: Level = c"levelCurrent";
        field level_main_menu: Level = c"levelMainMenu";
        field level_lobby_menu: Level = c"levelLobbyMenu";
        field previous_run_level: Level = c"previousRunLevel";
        field levels_completed: i32 = c"levelsCompleted";
        field level_is_shop: MonoBool = c"levelIsShop";
        field cosmetic_world_object_bad_luck_count: i32 = c"cosmeticWorldObjectBadLuckCount";
        field cosmetic_world_object_cooldown: f32 = c"cosmeticWorldObjectCooldown";
        static instance: RunManager = c"instance";
        method change_level = (c"ChangeLevel", ANY);
        method set_run_level = (c"SetRunLevel", Params(0));
    }
}

mono_class! {
    /// `GameDirector`.
    pub(crate) struct GameDirector in game_director = (ASM, c"", c"GameDirector") {
        field main_camera: Camera = c"MainCamera";
        field current_state: i32 = c"currentState";
        field player_list: ObjPtr = c"PlayerList";
        static instance: GameDirector = c"instance";
        method command_recording_director_set = (c"CommandRecordingDirectorSet", Params(1));
    }
}

mono_class! {
    /// `RecordingDirector`: the game's cinematic mode, which hides the HUD while it exists.
    pub(crate) struct RecordingDirector in recording_director = (ASM, c"", c"RecordingDirector") {
        static instance: RecordingDirector = c"instance";
    }
}

mono_class! {
    /// `GameManager`: game mode and lobby size.
    pub(crate) struct GameManager in game_manager = (ASM, c"", c"GameManager") {
        field max_players: i32 = c"maxPlayers";
        field max_players_photon: i32 = c"maxPlayersPhoton";
        static instance: GameManager = c"instance";
        method set_max_players = (c"SetMaxPlayers", Params(1));
    }
}

mono_class! {
    /// `GameDirector/gameState`.
    pub(crate) struct GameState in game_state = (ASM, c"", c"GameDirector/gameState") {
        literal main = c"Main";
    }
}

mono_class! {
    /// `SpectateCamera`: camera of a dead player.
    pub(crate) struct SpectateCamera in spectate_camera = (ASM, c"", c"SpectateCamera") {
        field head_energy: f32 = c"headEnergy";
        field head_energy_enough: MonoBool = c"headEnergyEnough";
        static instance: SpectateCamera = c"instance";
        method head_energy_logic = (c"HeadEnergyLogic", Params(0));
    }
}

mono_class! {
    /// `PlayerHealthGrab`.
    pub(crate) struct PlayerHealthGrab in player_health_grab = (ASM, c"", c"PlayerHealthGrab") {}
}

mono_class! {
    /// `PlayerAvatarVisuals`: the rendered model of a player.
    pub(crate) struct PlayerAvatarVisuals in player_avatar_visuals = (ASM, c"", c"PlayerAvatarVisuals") {
        field player_avatar: PlayerAvatar = c"playerAvatar";
        field is_menu_avatar: MonoBool = c"isMenuAvatar";
        field head_side_transform: Transform = c"headSideTransform";
        field leg_twist_transform: Transform = c"legTwistTransform";
        field show_self_override_timer: f32 = c"showSelfOverrideTimer";
        method update = (c"Update", Params(0));
    }
}

mono_class! {
    /// `MapToolController`.
    pub(crate) struct MapToolController in map_tool_controller = (ASM, c"", c"MapToolController") {
        field active: MonoBool = c"Active";
    }
}

mono_class! {
    /// `EnemyRigidbody`.
    pub(crate) struct EnemyRigidbody in enemy_rigidbody = (ASM, c"", c"EnemyRigidbody") {
        field phys_grab_object: PhysGrabObject = c"physGrabObject";
        field grab_shake_release_timer: f32 = c"grabShakeReleaseTimer";
        field grab_time_current: f32 = c"grabTimeCurrent";
        method fixed_update = (c"FixedUpdate", Params(0));
    }
}

mono_class! {
    /// `EnemyHealth`.
    pub(crate) struct EnemyHealth in enemy_health = (ASM, c"", c"EnemyHealth") {
        field health_current: i32 = c"healthCurrent";
        field health: i32 = c"health";
        field damage_resistance: f32 = c"damageResistance";
        field dead: MonoBool = c"dead";
        field dead_impulse: MonoBool = c"deadImpulse";
        method hurt_rpc = (c"HurtRPC", Params(3));
        method on_spawn = (c"OnSpawn", Params(0));
    }
}

mono_class! {
    /// `EnemyState`.
    pub(crate) struct EnemyState in enemy_state = (ASM, c"", c"EnemyState") {
        literal despawn = c"Despawn";
    }
}

mono_class! {
    /// `Enemy`.
    pub(crate) struct Enemy in enemy = (ASM, c"", c"Enemy") {
        field rigidbody: EnemyRigidbody = c"Rigidbody";
        field center_transform: Transform = c"CenterTransform";
        field health: EnemyHealth = c"Health";
        field current_state: i32 = c"CurrentState";
        field enemy_parent: EnemyParent = c"EnemyParent";
    }
}

mono_class! {
    /// `EnemyParent`: spawn wrapper of an enemy.
    pub(crate) struct EnemyParent in enemy_parent = (ASM, c"", c"EnemyParent") {
        field enemy: Enemy = c"Enemy";
        field spawned: MonoBool = c"Spawned";
        field enemy_name: ObjPtr = c"enemyName";
        method despawn = (c"Despawn", Params(0));
    }
}

mono_class! {
    /// `EnemySetup`: a spawnable enemy group.
    pub(crate) struct EnemySetup in enemy_setup = (ASM, c"", c"EnemySetup") {
        field spawn_objects: ObjPtr = c"spawnObjects";
    }
}

mono_class! {
    /// `EnemyDirector`.
    pub(crate) struct EnemyDirector in enemy_director = (ASM, c"", c"EnemyDirector") {
        field enemies_spawned: ObjPtr = c"enemiesSpawned";
        field enemies_difficulty1: ObjPtr = c"enemiesDifficulty1";
        field enemies_difficulty2: ObjPtr = c"enemiesDifficulty2";
        field enemies_difficulty3: ObjPtr = c"enemiesDifficulty3";
        field debug_no_vision: ObjPtr = c"debugNoVision";
        static instance: EnemyDirector = c"instance";
    }
}

mono_class! {
    /// `LevelGenerator`.
    pub(crate) struct LevelGenerator in level_generator = (ASM, c"", c"LevelGenerator") {
        field level_path_points: ObjPtr = c"LevelPathPoints";
        field level: Level = c"Level";
        static instance: LevelGenerator = c"Instance";
        method enemy_spawn = (c"EnemySpawn", ANY);
    }
}

mono_class! {
    /// `EnemySlowMouth` (the "Spewer").
    pub(crate) struct EnemySlowMouth in enemy_slow_mouth = (ASM, c"", c"EnemySlowMouth") {
        field attached_timer: f32 = c"attachedTimer";
    }
}

mono_class! {
    /// `MenuManager`.
    pub(crate) struct MenuManager in menu_manager = (ASM, c"", c"MenuManager") {
        field current_menu_state: i32 = c"currentMenuState";
        static instance: MenuManager = c"instance";
    }
}

mono_class! {
    /// `MenuManager/MenuState`.
    pub(crate) struct MenuState in menu_state = (ASM, c"", c"MenuManager/MenuState") {
        literal closed = c"Closed";
    }
}

mono_class! {
    /// `PhysGrabObjectImpactDetector`: damage handling of grabbable objects.
    pub(crate) struct PhysGrabObjectImpactDetector in impact_detector = (ASM, c"", c"PhysGrabObjectImpactDetector") {
        field is_valuable: MonoBool = c"isValuable";
        field photon_view: PhotonView = c"photonView";
        method break_object = (c"Break", ANY);
        method destroy_object = (c"DestroyObject", ANY);
        method heal_logic = (c"HealLogic", ANY);
        method impact_disable = (c"ImpactDisable", Params(1));
    }
}

mono_class! {
    /// `ItemBattery`.
    pub(crate) struct ItemBattery in item_battery = (ASM, c"", c"ItemBattery") {
        field battery_life: f32 = c"batteryLife";
        field phys_grab_object: PhysGrabObject = c"physGrabObject";
        method update = (c"Update", Params(0));
    }
}

mono_class! {
    /// `ValuableObject`.
    pub(crate) struct ValuableObject in valuable_object = (ASM, c"", c"ValuableObject") {
        field phys_grab_object: PhysGrabObject = c"physGrabObject";
        field dollar_value_current: f32 = c"dollarValueCurrent";
        field dollar_value_original: f32 = c"dollarValueOriginal";
        field dollar_value_override: i32 = c"dollarValueOverride";
    }
}

mono_class! {
    /// `ValuableDirector/CosmeticWorldObjectSetup`.
    pub(crate) struct CosmeticWorldObjectSetup in cosmetic_setup = (ASM, c"", c"ValuableDirector/CosmeticWorldObjectSetup") {
        field prefab: PrefabRef = c"prefab";
    }
}

mono_class! {
    /// `ValuableDirector`.
    pub(crate) struct ValuableDirector in valuable_director = (ASM, c"", c"ValuableDirector") {
        field valuable_list: ObjPtr = c"valuableList";
        field cosmetic_world_object_setups: ObjPtr = c"cosmeticWorldObjectSetups";
        field cosmetic_world_objects_level_loop: i32 = c"cosmeticWorldObjectsLevelLoop";
        field cosmetic_world_objects_level_loops_max: i32 = c"cosmeticWorldObjectsLevelLoopsMax";
        field cosmetic_world_object_debug: i32 = c"cosmeticWorldObjectDebug";
        static instance: ValuableDirector = c"instance";
        method cosmetic_loops_clamped_get = (c"CosmeticWorldObjectLevelLoopsClampedGet", Params(0));
    }
}

mono_class! {
    /// `ItemGun`.
    pub(crate) struct ItemGun in item_gun = (ASM, c"", c"ItemGun") {
        field phys_grab_object: PhysGrabObject = c"physGrabObject";
        field gun_muzzle: Transform = c"gunMuzzle";
        field gun_range: f32 = c"gunRange";
        field gun_recoil_force: f32 = c"gunRecoilForce";
        field camera_shake_multiplier: f32 = c"cameraShakeMultiplier";
        field camera_impact_multiplier: f32 = c"cameraImpactMultiplier";
        method update = (c"Update", Params(0));
        method fixed_update = (c"FixedUpdate", Params(0));
        method aim_rotation_get = (c"AimRotationGet", Params(5));
        method aim_gravity_rotation_get = (c"AimGravityRotationGet", Params(2));
    }
}

mono_class! {
    /// `Item`: a shop item description.
    pub(crate) struct Item in item = (ASM, c"", c"Item") {
        field prefab: PrefabRef = c"prefab";
        field item_name: ObjPtr = c"itemName";
    }
}

mono_class! {
    /// `StatsManager`.
    pub(crate) struct StatsManager in stats_manager = (ASM, c"", c"StatsManager") {
        field item_dictionary: ObjPtr = c"itemDictionary";
        field player_upgrade_crouch_rest: ObjPtr = c"playerUpgradeCrouchRest";
        field player_upgrade_death_head_battery: ObjPtr = c"playerUpgradeDeathHeadBattery";
        field player_upgrade_extra_jump: ObjPtr = c"playerUpgradeExtraJump";
        field player_upgrade_health: ObjPtr = c"playerUpgradeHealth";
        field player_upgrade_launch: ObjPtr = c"playerUpgradeLaunch";
        field player_upgrade_map_player_count: ObjPtr = c"playerUpgradeMapPlayerCount";
        field player_upgrade_range: ObjPtr = c"playerUpgradeRange";
        field player_upgrade_speed: ObjPtr = c"playerUpgradeSpeed";
        field player_upgrade_stamina: ObjPtr = c"playerUpgradeStamina";
        field player_upgrade_strength: ObjPtr = c"playerUpgradeStrength";
        field player_upgrade_throw: ObjPtr = c"playerUpgradeThrow";
        field player_upgrade_tumble_climb: ObjPtr = c"playerUpgradeTumbleClimb";
        field player_upgrade_tumble_wings: ObjPtr = c"playerUpgradeTumbleWings";
        static instance: StatsManager = c"instance";
        method get_run_stat_currency = (c"GetRunStatCurrency", Params(0));
    }
}

mono_class! {
    /// `PunManager`.
    pub(crate) struct PunManager in pun_manager = (ASM, c"", c"PunManager") {
        field photon_view: PhotonView = c"photonView";
        static instance: PunManager = c"instance";
        method set_run_stat_set = (c"SetRunStatSet", Params(2));
        method tester_upgrade_command_rpc = (c"TesterUpgradeCommandRPC", Params(4));
    }
}

mono_class! {
    /// `ExtractionPoint`.
    pub(crate) struct ExtractionPoint in extraction_point = (ASM, c"", c"ExtractionPoint") {
        field is_locked: MonoBool = c"isLocked";
        field current_state: i32 = c"currentState";
        field extraction_area: GameObject = c"extractionArea";
        method state_set = (c"StateSet", Params(1));
        method on_click = (c"OnClick", Params(0));
    }
}

mono_class! {
    /// `ExtractionPoint/State`.
    pub(crate) struct ExtractionState in extraction_state = (ASM, c"", c"ExtractionPoint/State") {
        literal complete = c"Complete";
        literal idle = c"Idle";
        literal success = c"Success";
    }
}

mono_class! {
    /// `CosmeticWorldObject`: a cosmetic box in the level.
    pub(crate) struct CosmeticWorldObject in cosmetic_world_object = (ASM, c"", c"CosmeticWorldObject") {
        field rarity: i32 = c"rarity";
        field phys_grab_object: PhysGrabObject = c"physGrabObject";
        field not_valuable_object: NotValuableObject = c"notValuableObject";
    }
}

mono_class! {
    /// `NotValuableObject`: a breakable object without a price, such as a cosmetic box.
    pub(crate) struct NotValuableObject in not_valuable_object = (ASM, c"", c"NotValuableObject") {
        field health_current: i32 = c"healthCurrent";
        field health_max: i32 = c"healthMax";
    }
}

mono_class! {
    /// `RoundDirector`.
    pub(crate) struct RoundDirector in round_director = (ASM, c"", c"RoundDirector") {
        field extraction_point_active: MonoBool = c"extractionPointActive";
        field extraction_point_current: ExtractionPoint = c"extractionPointCurrent";
        field extraction_point_list: ObjPtr = c"extractionPointList";
        field cosmetic_world_objects: ObjPtr = c"cosmeticWorldObjects";
        field cosmetic_world_objects_extracted: ObjPtr = c"cosmeticWorldObjectsExtracted";
        static instance: RoundDirector = c"instance";
    }
}

mono_class! {
    /// `PlayerLocalCamera`: the camera rig of the local player.
    pub(crate) struct PlayerLocalCamera in player_local_camera = (ASM, c"", c"PlayerLocalCamera") {
        method get_override_transform = (c"GetOverrideTransform", Params(0));
    }
}

mono_class! {
    /// `CameraAim`: turns the player camera from mouse or gamepad input.
    pub(crate) struct CameraAim in camera_aim = (ASM, c"", c"CameraAim") {
        field aim_vertical: f32 = c"aimVertical";
        field aim_horizontal: f32 = c"aimHorizontal";
        field aim_target_timer: f32 = c"AimTargetTimer";
        static instance: CameraAim = c"Instance";
        method set_player_aim = (c"SetPlayerAim", Params(2));
    }
}

mono_class! {
    /// `MenuPageSaves`: the save file list of the main menu.
    pub(crate) struct MenuPageSaves in menu_page_saves = (ASM, c"", c"MenuPageSaves") {
        field max_save_files: i32 = c"maxSaveFiles";
        method on_new_game = (c"OnNewGame", Params(0));
    }
}

mono_class! {
    /// `TruckSafetySpawnPoint`.
    pub(crate) struct TruckSafetySpawnPoint in truck_safety_spawn_point = (ASM, c"", c"TruckSafetySpawnPoint") {
        static instance: TruckSafetySpawnPoint = c"instance";
    }
}

mono_class! {
    /// `PlayerDeathHead`: the head left by a dead player.
    pub(crate) struct PlayerDeathHead in player_death_head = (ASM, c"", c"PlayerDeathHead") {
        field colliders: ObjPtr = c"colliders";
        field mesh_renderers: ObjPtr = c"meshRenderers";
    }
}

mono_class! {
    /// `MetaManager`: cosmetics collection.
    pub(crate) struct MetaManager in meta_manager = (ASM, c"", c"MetaManager") {
        field cosmetic_assets: ObjPtr = c"cosmeticAssets";
        field cosmetic_type_assets: ObjPtr = c"cosmeticTypeAssets";
        field cosmetic_unlocks: ObjPtr = c"cosmeticUnlocks";
        field cosmetic_tokens: ObjPtr = c"cosmeticTokens";
        field save_path: ObjPtr = c"savePath";
        static instance: MetaManager = c"instance";
        method save = (c"Save", Params(0));
        method load = (c"Load", Params(0));
        method cosmetic_player_update_local = (c"CosmeticPlayerUpdateLocal", Params(2));
        method cosmetic_unlock_all = (c"CosmeticUnlockAll", Params(0));
        method reset = (c"Reset", Params(0));
    }
}

mono_class! {
    /// `CosmeticAsset`: one cosmetic of the collection, a scriptable object listed in `MetaManager.cosmeticAssets`.
    pub(crate) struct CosmeticAsset in cosmetic_asset = (ASM, c"", c"CosmeticAsset") {
        field status: i32 = c"status";
        field asset_name: ObjPtr = c"assetName";
        field cosmetic_type: i32 = c"type";
        field rarity: i32 = c"rarity";
    }
}

mono_class! {
    /// `CosmeticAsset.Status`: development stage of a cosmetic.
    pub(crate) struct CosmeticStatus in cosmetic_status = (ASM, c"", c"CosmeticAsset/Status") {
        literal wip = c"WIP";
        literal first_iteration = c"FirstIteration";
        literal need_revision = c"NeedRevision";
        literal finalized = c"Finalized";
    }
}

mono_class! {
    /// `CosmeticTypeAsset`: display name of a cosmetic slot type.
    pub(crate) struct CosmeticTypeAsset in cosmetic_type_asset = (ASM, c"", c"CosmeticTypeAsset") {
        field cosmetic_type: i32 = c"type";
        field type_name: ObjPtr = c"typeName";
    }
}

mono_class! {
    /// `CosmeticTokenUI`: the HUD row of cosmetic tokens.
    pub(crate) struct CosmeticTokenUi in cosmetic_token_ui = (ASM, c"", c"CosmeticTokenUI") {
        static instance: CosmeticTokenUi = c"instance";
        method setup = (c"Setup", Params(0));
    }
}

mono_class! {
    /// `Map`: the in-game map shown by the map tool.
    pub(crate) struct Map in map = (ASM, c"", c"Map") {
        field map_modules: ObjPtr = c"MapModules";
        field scale: f32 = c"Scale";
        field layer_height: f32 = c"LayerHeight";
        static instance: Map = c"Instance";
    }
}

mono_class! {
    /// `MapObject`: the scaled copy of a level floor or wall on the map; `parent` is the level piece it copies.
    pub(crate) struct MapObject in map_object = (ASM, c"", c"MapObject") {
        field parent: Transform = c"parent";
    }
}

mono_class! {
    /// `DirtFinderMapFloor`: marks a level piece that the map draws as floor.
    pub(crate) struct DirtFinderMapFloor in dirt_finder_map_floor = (ASM, c"", c"DirtFinderMapFloor") {
        field kind: i32 = c"Type";
    }
}

mono_class! {
    /// `DirtFinderMapWall`: marks a level piece that the map draws as a wall, door or stairs.
    pub(crate) struct DirtFinderMapWall in dirt_finder_map_wall = (ASM, c"", c"DirtFinderMapWall") {
        field kind: i32 = c"Type";
    }
}

mono_class! {
    /// `MapModule`: the cover over one level module on the map, removed once the module is explored.
    pub(crate) struct MapModule in map_module = (ASM, c"", c"MapModule") {
        method hide = (c"Hide", Params(0));
    }
}

mono_class! {
    /// `DebugCommandHandler`: the chat command handler, which also runs the developers' free camera in its `Update`.
    pub(crate) struct DebugCommandHandler in debug_command_handler = (ASM, c"", c"DebugCommandHandler") {
        field debug_free_cam: MonoBool = c"debugFreeCam";
        field freecam_position: Vector3 = c"freecamPosition";
        field freecam_smoothed_position: Vector3 = c"freecamSmoothedPosition";
        field freecam_velocity: Vector3 = c"freecamVelocity";
        field freecam_speed: f32 = c"freecamSpeed";
        field freecam_smoothing: MonoBool = c"freecamSmoothing";
        static instance: DebugCommandHandler = c"instance";
    }
}

/// Resolves every binding declared in this module.
///
/// Must run on a thread attached to the runtime, because static field lookup may execute class constructors.
///
/// # Errors
///
/// Returns every failed binding at once (see [`MonoError::collect`]), so a single launch reports all names that changed in the game.
pub(crate) fn resolve_all() -> Result<(), MonoError> {
    MonoError::collect([
        PrefabRef::resolve(),
        PlayerAvatar::resolve(),
        PlayerHealth::resolve(),
        PlayerVoiceChat::resolve(),
        PlayerController::resolve(),
        PlayerTumble::resolve(),
        FlashlightController::resolve(),
        ItemToggle::resolve(),
        ItemAttributes::resolve(),
        ItemEquippable::resolve(),
        Inventory::resolve(),
        InventorySpot::resolve(),
        BatteryVisualLogic::resolve(),
        InventoryUi::resolve(),
        InputGlyphText::resolve(),
        InputManager::resolve(),
        ItemUpgrade::resolve(),
        ItemHealthPack::resolve(),
        SemiFunc::resolve(),
        PhysGrabObject::resolve(),
        PhysGrabber::resolve(),
        LevelValuables::resolve(),
        Level::resolve(),
        RunManager::resolve(),
        GameDirector::resolve(),
        GameState::resolve(),
        SpectateCamera::resolve(),
        PlayerHealthGrab::resolve(),
        PlayerAvatarVisuals::resolve(),
        MapToolController::resolve(),
        EnemyRigidbody::resolve(),
        EnemyHealth::resolve(),
        EnemyState::resolve(),
        Enemy::resolve(),
        EnemyParent::resolve(),
        EnemySetup::resolve(),
        EnemyDirector::resolve(),
        LevelGenerator::resolve(),
        EnemySlowMouth::resolve(),
        MenuManager::resolve(),
        MenuState::resolve(),
        PhysGrabObjectImpactDetector::resolve(),
        ItemBattery::resolve(),
        ValuableObject::resolve(),
        CosmeticWorldObjectSetup::resolve(),
        ValuableDirector::resolve(),
        ItemGun::resolve(),
        Item::resolve(),
        StatsManager::resolve(),
        PunManager::resolve(),
        ExtractionPoint::resolve(),
        ExtractionState::resolve(),
        CosmeticWorldObject::resolve(),
        NotValuableObject::resolve(),
        RoundDirector::resolve(),
        TruckSafetySpawnPoint::resolve(),
        MenuPageSaves::resolve(),
        RecordingDirector::resolve(),
        GameManager::resolve(),
        ItemManager::resolve(),
        ShopKeeperItemReaction::resolve(),
        WorldSpaceUIParent::resolve(),
        ValueLostStyle::resolve(),
        MapObject::resolve(),
        DirtFinderMapFloor::resolve(),
        DirtFinderMapWall::resolve(),
        PlayerLocalCamera::resolve(),
        CameraAim::resolve(),
        PlayerDeathHead::resolve(),
        MetaManager::resolve(),
        Map::resolve(),
        MapModule::resolve(),
        DebugCommandHandler::resolve(),
        CosmeticBoxDebug::resolve(),
        CosmeticAsset::resolve(),
        CosmeticStatus::resolve(),
        CosmeticTypeAsset::resolve(),
        CosmeticTokenUi::resolve(),
    ])
}

/// Reads a static singleton field such as `RunManager.instance`.
///
/// # Safety
///
/// `field` must be the resolved address of a static reference field.
pub(crate) unsafe fn read_static<T: Copy>(field: *mut T) -> T {
    // SAFETY: guaranteed by the caller; static storage stays valid for the process lifetime.
    unsafe { field.read() }
}

/// Reads an instance field.
///
/// # Safety
///
/// `field` must point into a live object, as returned by a field accessor of a non-null binding.
pub(crate) unsafe fn read<T: Copy>(field: *mut T) -> T {
    // SAFETY: guaranteed by the caller.
    unsafe { field.read() }
}

/// Writes an instance field.
///
/// # Safety
///
/// `field` must point into a live object, as returned by a field accessor of a non-null binding.
pub(crate) unsafe fn write<T>(field: *mut T, value: T) {
    // SAFETY: guaranteed by the caller.
    unsafe { field.write(value) }
}

impl SemiFunc {
    fn flag(method: crate::mono::Method) -> CallResult<bool> {
        // SAFETY: attached thread; the flags used with this helper are static `bool ()`.
        let value = unsafe { call_thunk!(method, "SemiFunc flag", fn() -> MonoBool, ()) }?;
        Ok(value != 0)
    }

    /// `SemiFunc.MainCamera()`.
    pub(crate) fn camera() -> CallResult<Camera> {
        // SAFETY: attached thread; the method is static `Camera ()`.
        unsafe {
            call_thunk!(
                Self::main_camera(),
                "SemiFunc.MainCamera",
                fn() -> Camera,
                ()
            )
        }
    }

    /// `SemiFunc.IsMasterClientOrSingleplayer()`.
    pub(crate) fn is_host() -> CallResult<bool> {
        Self::flag(Self::is_master_client_or_singleplayer())
    }

    /// `SemiFunc.RunIsLevel()`: a regular level, not the lobby, the shop or a menu.
    pub(crate) fn is_level() -> CallResult<bool> {
        Self::flag(Self::run_is_level())
    }

    /// `SemiFunc.RunIsShop()`: the shop between levels.
    pub(crate) fn is_shop() -> CallResult<bool> {
        Self::flag(Self::run_is_shop())
    }

    /// `SemiFunc.IsMultiplayer()`.
    pub(crate) fn multiplayer() -> CallResult<bool> {
        Self::flag(Self::is_multiplayer())
    }

    /// `SemiFunc.IsMasterClient()`.
    pub(crate) fn master_client() -> CallResult<bool> {
        Self::flag(Self::is_master_client())
    }

    /// `SemiFunc.PhotonViewIDPlayerAvatarLocal()`.
    pub(crate) fn local_view_id() -> CallResult<i32> {
        // SAFETY: attached thread; the method is static `int ()`.
        unsafe {
            call_thunk!(
                Self::photon_view_id_player_avatar_local(),
                "SemiFunc.PhotonViewIDPlayerAvatarLocal",
                fn() -> i32,
                ()
            )
        }
    }

    /// `SemiFunc.LayerMaskGetVisionObstruct()` as a raw mask.
    pub(crate) fn vision_obstruct_mask() -> CallResult<i32> {
        // SAFETY: attached thread; the method is static `LayerMask ()`, returned boxed; LayerMask wraps a single int.
        let boxed = unsafe {
            call_thunk!(
                Self::layer_mask_get_vision_obstruct(),
                "SemiFunc.LayerMaskGetVisionObstruct",
                fn() -> *const crate::mono::Boxed<i32>,
                ()
            )
        }?;
        // SAFETY: the thunk returns a boxed LayerMask, which is a single int.
        unsafe { crate::mono::Boxed::unbox(boxed) }.ok_or(unity::CallError::Null("LayerMask"))
    }

    /// `SemiFunc.PlayerGetName(player)`.
    pub(crate) fn player_name(player: PlayerAvatar) -> CallResult<Option<String>> {
        require(player.0, "PlayerAvatar")?;
        // SAFETY: attached thread; the method is static `string (PlayerAvatar)`.
        let name = unsafe {
            call_thunk!(
                Self::player_get_name(),
                "SemiFunc.PlayerGetName",
                fn(PlayerAvatar) -> ObjPtr,
                (player)
            )
        }?;
        // SAFETY: the thunk returned null or a live string.
        Ok(unsafe { crate::mono::read_string(name) })
    }
}

impl PrefabRef {
    /// `PrefabRef.Prefab`: loads the prefab if needed.
    pub(crate) fn prefab(self) -> CallResult<GameObject> {
        require(self.0, "PrefabRef")?;
        // SAFETY: attached thread; the getter is `GameObject (PrefabRef)`.
        unsafe {
            call_thunk!(
                Self::get_prefab(),
                "PrefabRef.get_Prefab",
                fn(PrefabRef) -> GameObject,
                (self)
            )
        }
    }
}
