//! Headless integration tests for the 50-app authoritative multiplayer slice:
//! runtime flattening + `session-state`, input validation, real client/server
//! command prediction, shared pickup, security rejections, snapshot tracker
//! events, background `NetClient` wrapper with UDP + lease reconnect, and the
//! dedicated `trit-slice-server` binary.

use std::collections::BTreeMap;
use std::net::SocketAddr;
use std::process::{Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use trit_netcode::ReplicationSnapshot;
use trit_netsvc::{
    ClientAuth, ClientState, MAX_SCENE_TICK_INTERVAL_NS, SceneClientConfig, SceneClientService,
    SceneCommandAck, SceneComponentCommand, SceneComponentPredictionConfig, SceneInputHandler,
};
use trit_scene::{ComponentValue, EntityId, Q16_ONE, Q30_ONE, Scene, Transform};
use trit_secure::{AuthCredentials, SecureConnector, ServerIdentity};
use trit_view_adapter::ShapeSpec;
use trit_window::net::{
    self, BoundSliceServer, NetClient, NetClientConfig, NetClientStatus, NetPose, SessionState,
    SliceInputHandler, SliceServerOptions, SnapshotTracker, activation_commands, find_player_slot,
    player_transform_value, snapshot_instances, yaw_rotation_q30,
};
use trit_window::slice::{RESOURCE_LOST_EMITTED, RESOURCE_WON_EMITTED, SLICE_FIXED_STEP_NS};

fn manual_options(udp: bool) -> SliceServerOptions {
    let (cert_pem, key_pem) = net::load_dev_pems().expect("dev pems");
    let secret = net::dev_psk_secret();
    SliceServerOptions {
        bind: "127.0.0.1:0".to_owned(),
        udp_bind: udp.then(|| "127.0.0.1:0".to_owned()),
        cert_pem,
        key_pem,
        psk: vec![
            ("alice".to_owned(), secret),
            ("bob".to_owned(), secret),
            ("pilot".to_owned(), secret),
        ],
        passwords: Vec::new(),
        lease_ticks: 50,
        tick_interval_ns: MAX_SCENE_TICK_INTERVAL_NS,
        max_clients: 8,
    }
}

fn identity_and_cert() -> (ServerIdentity, String) {
    let (cert_pem, key_pem) = net::load_dev_pems().expect("dev pems");
    let identity = ServerIdentity::from_pem(&cert_pem, &key_pem).expect("dev identity");
    (identity, cert_pem)
}

fn connect_client(cert_pem: &str, addr: SocketAddr, user: &str, name: &str) -> SceneClientService {
    let connector = SecureConnector::new_with_config(cert_pem, net::default_client_secure_config())
        .expect("connector");
    let credentials = AuthCredentials::new(user, net::dev_psk_secret()).expect("credentials");
    let config = SceneClientConfig {
        server_name: "localhost".to_owned(),
        connect_timeout: Duration::from_secs(3),
        prediction: None,
        command_prediction: Some(SceneComponentPredictionConfig::default()),
        udp: None,
        ..SceneClientConfig::default()
    };
    SceneClientService::connect(connector, addr, name, ClientAuth::Psk(credentials), config)
        .expect("client connects")
}

fn pump_while_connecting<T: Send>(
    server: &mut BoundSliceServer,
    work: impl FnOnce() -> T + Send,
) -> T {
    thread::scope(|scope| {
        let handle = scope.spawn(work);
        while !handle.is_finished() {
            let _ = server.service.poll(Duration::from_millis(2));
        }
        handle.join().expect("connect worker panicked")
    })
}

fn pump_until(
    server: &mut BoundSliceServer,
    mut condition: impl FnMut(&mut BoundSliceServer) -> bool,
) -> bool {
    let deadline = Instant::now() + Duration::from_secs(8);
    loop {
        let _ = server.service.poll(Duration::from_millis(2));
        if condition(server) {
            return true;
        }
        if Instant::now() >= deadline {
            return false;
        }
    }
}

fn pump_clients_until(
    server: &mut BoundSliceServer,
    clients: &mut [&mut SceneClientService],
    mut condition: impl FnMut(&mut [&mut SceneClientService]) -> bool,
) -> bool {
    let deadline = Instant::now() + Duration::from_secs(8);
    loop {
        let _ = server.service.poll(Duration::from_millis(2));
        for client in clients.iter_mut() {
            let _ = client.poll(Duration::from_millis(6));
        }
        if condition(clients) {
            return true;
        }
        if Instant::now() >= deadline {
            return false;
        }
    }
}

fn entity_named(scene: &Scene, name: &str) -> EntityId {
    scene
        .entities()
        .into_iter()
        .find(|id| scene.name(*id) == Some(name))
        .unwrap_or_else(|| panic!("entity {name} not found"))
}

fn slot_in_scene(scene: &Scene, client_id: u64) -> EntityId {
    let wanted = client_id as i64;
    scene
        .entities()
        .into_iter()
        .find(|id| {
            scene
                .entity(*id)
                .and_then(|entity| entity.component(net::PLAYER_SLOT_COMPONENT))
                .and_then(ComponentValue::as_i64)
                == Some(wanted)
        })
        .unwrap_or_else(|| panic!("player slot {client_id} not found"))
}

fn command_pending(client: &SceneClientService) -> usize {
    client
        .command_predictor()
        .map_or(0, |predictor| predictor.pending_len())
}

fn default_pose_at(position_mm: [i64; 3]) -> NetPose {
    NetPose {
        position_mm,
        rotation_q30: [0, 0, 0, Q30_ONE],
        yaw_mdeg: 0,
    }
}

fn activation_payloads(
    slot: EntityId,
    client_id: u64,
    name: &str,
    pose: NetPose,
) -> Vec<ComponentValue> {
    activation_commands(slot, client_id, name, pose)
        .unwrap()
        .into_iter()
        .map(|command| trit_netsvc::encode_component_command(&command).unwrap())
        .collect()
}

fn session_components(snapshot: &ReplicationSnapshot) -> &BTreeMap<String, ComponentValue> {
    snapshot
        .entities
        .values()
        .find(|components| {
            components
                .get(net::SESSION_STATE_COMPONENT)
                .and_then(ComponentValue::as_bool)
                == Some(true)
        })
        .expect("session-state entity in snapshot")
}

#[test]
fn runtime_flattening_handler_validation_and_authoritative_pickup() {
    let (mut runtime, state) = net::build_multiplayer_runtime().expect("multiplayer runtime");
    let crystal1 = entity_named(runtime.scene(), "crystal-1");
    assert_eq!(
        runtime.scene().transform(crystal1).unwrap().translation_mm,
        [0, 1_600, 4_500],
        "flattened crystal is in world space"
    );
    let post = entity_named(runtime.scene(), "rotated-post");
    let post_transform = runtime.scene().transform(post).unwrap();
    assert_eq!(post_transform.translation_mm, [4_036, 1_000, 1_564]);
    assert_ne!(post_transform.rotation_q30, [0, 0, 0, Q30_ONE]);
    assert!(runtime.scene().parent(post).is_none());
    let state_components = runtime.scene().entity(state).unwrap().components();
    assert_eq!(
        state_components.get(net::SESSION_STATE_COMPONENT),
        Some(&ComponentValue::Bool(true))
    );
    assert_eq!(
        state_components.get(net::SESSION_TOTAL_COMPONENT),
        Some(&ComponentValue::Int(8))
    );

    let mut handler = SliceInputHandler::new();
    let slot = slot_in_scene(runtime.scene(), 1);
    let client = trit_netsvc::SceneClientId::new(1).unwrap();
    let pose = NetPose {
        position_mm: [0, 1_600, 3_050],
        rotation_q30: yaw_rotation_q30(90.0),
        yaw_mdeg: 90_000,
    };
    let payloads = activation_payloads(slot, 1, "ALICE", pose);
    assert_eq!(payloads.len(), 6);
    // Configuring before claiming player.owner is rejected.
    assert!(
        handler
            .apply(&mut runtime, client, 1, &payloads[1])
            .is_err()
    );
    let mut seq = 0u64;
    for payload in &payloads {
        seq += 1;
        handler.apply(&mut runtime, client, seq, payload).unwrap();
    }
    let transform = runtime.scene().transform(slot).unwrap();
    assert_eq!(transform.translation_mm, [0, 1_600, 3_050]);
    assert_ne!(transform.rotation_q30, [0, 0, 0, Q30_ONE]);
    assert_eq!(
        runtime
            .scene()
            .entity(slot)
            .unwrap()
            .component(net::PLAYER_OWNER_COMPONENT),
        Some(&ComponentValue::Int(1))
    );
    assert_eq!(
        runtime
            .scene()
            .entity(slot)
            .unwrap()
            .component(net::PLAYER_CALLSIGN_COMPONENT),
        Some(&ComponentValue::Text("ALICE".to_owned()))
    );
    assert_eq!(
        runtime
            .scene()
            .entity(slot)
            .unwrap()
            .component("render.asset"),
        Some(&ComponentValue::Int(net::expected_player_asset(1)))
    );
    assert_eq!(
        runtime
            .scene()
            .entity(slot)
            .unwrap()
            .component("render.half_mm"),
        Some(&ComponentValue::Vec3i([300, 450, 300]))
    );
    // Re-claiming the slot is idempotent; slot count is fixed at 16.
    seq += 1;
    handler
        .apply(&mut runtime, client, seq, &payloads[0])
        .unwrap();
    let slot_entities: Vec<EntityId> = runtime
        .scene()
        .entities()
        .into_iter()
        .filter(|id| {
            runtime
                .scene()
                .entity(*id)
                .unwrap()
                .component(net::PLAYER_SLOT_COMPONENT)
                .is_some()
        })
        .collect();
    assert_eq!(slot_entities.len() as u64, net::NET_PLAYER_SLOTS);
    assert_eq!(slot_in_scene(runtime.scene(), 1), slot);

    // Valid small transform command accepted.
    let moved = player_transform_value([100, 1_700, 3_100], yaw_rotation_q30(45.0)).unwrap();
    handler
        .apply(
            &mut runtime,
            client,
            3,
            &trit_netsvc::encode_component_command(&SceneComponentCommand::SetComponent {
                entity: slot,
                name: "transform".to_owned(),
                value: moved,
            })
            .unwrap(),
        )
        .unwrap();
    assert_eq!(
        runtime.scene().transform(slot).unwrap().translation_mm,
        [100, 1_700, 3_100]
    );

    // Large step, out-of-bounds, wrong entity, wrong component, wrong scale are rejected.
    let too_far = player_transform_value(
        [100, 1_700, 3_100 + net::NET_MAX_STEP_MM + 1],
        [0, 0, 0, Q30_ONE],
    )
    .unwrap();
    let outside =
        player_transform_value([net::NET_ARENA_MM + 1, 1_600, 0], [0, 0, 0, Q30_ONE]).unwrap();
    let bad_scale = Transform::from_trs(
        [100, 1_700, 3_100],
        [0, 0, 0, Q30_ONE],
        [Q16_ONE * 2, Q16_ONE, Q16_ONE],
    )
    .to_component_value()
    .unwrap();
    let own_cmd = |value: ComponentValue| {
        trit_netsvc::encode_component_command(&SceneComponentCommand::SetComponent {
            entity: slot,
            name: "transform".to_owned(),
            value,
        })
        .unwrap()
    };
    assert!(
        handler
            .apply(&mut runtime, client, 4, &own_cmd(too_far.clone()))
            .is_err()
    );
    assert!(
        handler
            .apply(&mut runtime, client, 5, &own_cmd(outside))
            .is_err()
    );
    assert!(
        handler
            .apply(&mut runtime, client, 6, &own_cmd(bad_scale))
            .is_err()
    );
    let wrong_entity =
        trit_netsvc::encode_component_command(&SceneComponentCommand::SetComponent {
            entity: crystal1,
            name: "transform".to_owned(),
            value: player_transform_value([0, 1_600, 3_050], yaw_rotation_q30(0.0)).unwrap(),
        })
        .unwrap();
    assert!(
        handler
            .apply(&mut runtime, client, 7, &wrong_entity)
            .is_err()
    );
    let wrong_component =
        trit_netsvc::encode_component_command(&SceneComponentCommand::SetComponent {
            entity: slot,
            name: "render.asset".to_owned(),
            value: ComponentValue::Int(1),
        })
        .unwrap();
    assert!(
        handler
            .apply(&mut runtime, client, 8, &wrong_component)
            .is_err()
    );
    let remove = trit_netsvc::encode_component_command(&SceneComponentCommand::RemoveComponent {
        entity: slot,
        name: "transform".to_owned(),
    })
    .unwrap();
    seq += 1;
    assert!(handler.apply(&mut runtime, client, seq, &remove).is_err());
    // Another client cannot touch slot 1, and cannot configure its own slot
    // before claiming it; an out-of-range client id has no reserved slot.
    let other_client = trit_netsvc::SceneClientId::new(2).unwrap();
    assert!(
        handler
            .apply(&mut runtime, other_client, 1, &own_cmd(too_far.clone()))
            .is_err()
    );
    let slot2 = slot_in_scene(runtime.scene(), 2);
    let slot2_pose = default_pose_at([3_000, 1_600, -12_000]);
    let slot2_payloads = activation_payloads(slot2, 2, "BOB", slot2_pose);
    assert!(
        handler
            .apply(&mut runtime, other_client, 2, &slot2_payloads[1])
            .is_err()
    );
    let no_slot_client = trit_netsvc::SceneClientId::new(net::NET_PLAYER_SLOTS + 1).unwrap();
    assert!(
        handler
            .apply(&mut runtime, no_slot_client, 1, &own_cmd(too_far))
            .is_err()
    );

    // One step: player at [100,1700,3100] is within 1450mm horizontally of
    // crystal 1 at [0,1600,4500], so the authoritative pickup despawns it.
    runtime.step().expect("step");
    assert!(!runtime.scene().contains(crystal1));
    let state_components = runtime.scene().entity(state).unwrap().components();
    assert_eq!(
        state_components.get(net::SESSION_COLLECTED_COMPONENT),
        Some(&ComponentValue::Int(1))
    );
    assert_eq!(
        state_components.get(net::SESSION_PLAYERS_COMPONENT),
        Some(&ComponentValue::Int(1))
    );
    assert_eq!(
        state_components.get(net::SESSION_WON_COMPONENT),
        Some(&ComponentValue::Bool(false))
    );
    assert_eq!(
        state_components.get(net::SESSION_LOST_COMPONENT),
        Some(&ComponentValue::Bool(false))
    );

    // Win/loss freeze: force won and ensure pickup/mission stop mutating.
    let mut winner = net::build_multiplayer_runtime().unwrap().0;
    winner
        .resources_mut()
        .insert(RESOURCE_WON_EMITTED, ComponentValue::Bool(true))
        .unwrap();
    winner
        .resources_mut()
        .insert(RESOURCE_LOST_EMITTED, ComponentValue::Bool(false))
        .unwrap();
    let mut winner_handler = SliceInputHandler::new();
    let winner_slot = slot_in_scene(winner.scene(), 1);
    let winner_payloads =
        activation_payloads(winner_slot, 1, "WIN", default_pose_at([0, 1_600, 4_500]));
    for (index, payload) in winner_payloads.iter().enumerate() {
        winner_handler
            .apply(
                &mut winner,
                trit_netsvc::SceneClientId::new(1).unwrap(),
                index as u64 + 1,
                payload,
            )
            .unwrap();
    }
    let winner_crystal = entity_named(winner.scene(), "crystal-1");
    winner.step().unwrap();
    assert!(
        winner.scene().contains(winner_crystal),
        "pickup must freeze after a win was emitted"
    );
}

#[test]
fn tracker_derives_collect_win_lost_pulse_and_loops_once_per_tick() {
    let mut tracker = SnapshotTracker::new();
    let make = |tick: u64, crystal: bool, won: bool, lost: bool, pulse: i64| {
        let mut snapshot = ReplicationSnapshot::new(tick);
        let mut crystal_components = BTreeMap::new();
        crystal_components.insert("collectible".to_owned(), ComponentValue::Bool(true));
        crystal_components.insert(
            "transform".to_owned(),
            player_transform_value([0, 1_600, 4_500], [0, 0, 0, Q30_ONE]).unwrap(),
        );
        if crystal {
            snapshot
                .entities
                .insert(EntityId::new(50).unwrap(), crystal_components);
        }
        let mut state = BTreeMap::new();
        state.insert(
            net::SESSION_STATE_COMPONENT.to_owned(),
            ComponentValue::Bool(true),
        );
        state.insert(
            net::SESSION_COLLECTED_COMPONENT.to_owned(),
            ComponentValue::Int(i64::from(!crystal)),
        );
        state.insert(
            net::SESSION_TOTAL_COMPONENT.to_owned(),
            ComponentValue::Int(1),
        );
        state.insert(
            net::SESSION_REMAINING_NS_COMPONENT.to_owned(),
            ComponentValue::Int(42_000_000_000),
        );
        state.insert(
            net::SESSION_WON_COMPONENT.to_owned(),
            ComponentValue::Bool(won),
        );
        state.insert(
            net::SESSION_LOST_COMPONENT.to_owned(),
            ComponentValue::Bool(lost),
        );
        state.insert(
            net::SESSION_PLAYERS_COMPONENT.to_owned(),
            ComponentValue::Int(1),
        );
        state.insert(
            net::SESSION_PULSE_COMPONENT.to_owned(),
            ComponentValue::Int(pulse),
        );
        snapshot.entities.insert(EntityId::new(99).unwrap(), state);
        let mut loop_components = BTreeMap::new();
        loop_components.insert(
            "audio.loop".to_owned(),
            ComponentValue::Text("sentinel_hum".to_owned()),
        );
        loop_components.insert(
            "transform".to_owned(),
            player_transform_value([1_000, 2_000, 3_000], [0, 0, 0, Q30_ONE]).unwrap(),
        );
        snapshot
            .entities
            .insert(EntityId::new(7).unwrap(), loop_components);
        snapshot
    };
    let first = make(1, true, false, false, 3);
    let session = SessionState::from_snapshot(&first).expect("session state");
    assert_eq!(session.total, 1);
    assert_eq!(session.collected, 0);
    assert_eq!(session.remaining_ns, 42_000_000_000);
    let events = tracker.update(&first, Some(&session));
    assert!(events.tick_changed);
    assert!(events.loops_changed);
    assert_eq!(
        events.loop_entries,
        vec![("sentinel_hum".to_owned(), [1_000, 2_000, 3_000])]
    );
    assert!(events.collected_positions.is_empty());
    assert!(!events.won_fired && !events.lost_fired && events.pulses_fired == 0);
    // Repeated read of the same tick produces no events.
    assert_eq!(tracker.update(&first, Some(&session)), Default::default());

    let second = make(2, false, true, false, 5);
    let session = SessionState::from_snapshot(&second).unwrap();
    let events = tracker.update(&second, Some(&session));
    assert!(events.tick_changed);
    assert!(!events.loops_changed);
    assert_eq!(events.collected_positions, vec![[0, 1_600, 4_500]]);
    assert!(events.won_fired);
    assert!(!events.lost_fired);
    assert_eq!(events.pulses_fired, 2);

    let third = make(3, false, true, true, 6);
    let session = SessionState::from_snapshot(&third).unwrap();
    let events = tracker.update(&third, Some(&session));
    assert!(events.lost_fired);
    assert!(!events.won_fired);
    assert_eq!(events.pulses_fired, 1);
    // Tick regression re-baselines without firing collection events.
    let restarted = make(0, true, false, false, 0);
    let session = SessionState::from_snapshot(&restarted).unwrap();
    let events = tracker.update(&restarted, Some(&session));
    assert!(events.loops_changed);
    assert!(events.collected_positions.is_empty());
    assert!(!events.won_fired && !events.lost_fired);
}

#[test]
fn two_clients_predict_move_share_pickup_and_server_rejects_cheating() {
    let (_identity, cert_pem) = identity_and_cert();
    let mut server = net::bind_slice_server(&manual_options(false)).expect("bind server");
    let addr = server.addr;
    let crystal1 = entity_named(server.service.runtime().scene(), "crystal-1");

    let mut alice = pump_while_connecting(&mut server, || {
        connect_client(&cert_pem, addr, "alice", "ALICE")
    });
    let mut bob = pump_while_connecting(&mut server, || {
        connect_client(&cert_pem, addr, "bob", "BOB")
    });
    let alice_id = alice.client_id().unwrap();
    let bob_id = bob.client_id().unwrap();
    assert_eq!(alice_id.get(), 1);
    assert_eq!(bob_id.get(), 2);

    // The join snapshot already contains the reserved player slots; both
    // clients claim and configure their own slot with predicted commands.
    let alice_entity = find_player_slot(alice.replicated(), 1).expect("alice player slot");
    let bob_entity = find_player_slot(bob.replicated(), 2).expect("bob player slot");
    assert_ne!(alice_entity, bob_entity);
    for command in activation_commands(
        alice_entity,
        1,
        "ALICE",
        default_pose_at([0, 1_600, -12_000]),
    )
    .unwrap()
    {
        assert!(alice.predict_command(command).is_ok());
    }
    for command in activation_commands(
        bob_entity,
        2,
        "BOB",
        default_pose_at([3_000, 1_600, -12_000]),
    )
    .unwrap()
    {
        assert!(bob.predict_command(command).is_ok());
    }
    assert_eq!(command_pending(&alice), 6);
    assert_eq!(command_pending(&bob), 6);
    assert!(pump_until(&mut server, |server| {
        server.service.stats().inputs >= 12 && server.service.online_clients().len() == 2
    }));

    let report = server.service.step_once().unwrap();
    assert_eq!(report.ticks, 1);
    assert!(pump_clients_until(
        &mut server,
        &mut [&mut alice, &mut bob],
        |clients| clients.iter().all(|client| client.tick() >= 1)
    ));
    // Drain the acks produced by applying tick 1.
    assert!(pump_until(&mut server, |server| server
        .service
        .stats()
        .acks
        >= 2));
    assert_eq!(command_pending(&alice), 0);
    assert_eq!(command_pending(&bob), 0);
    assert_eq!(alice.acked_input_seq(), 6);
    assert_eq!(bob.acked_input_seq(), 6);
    let alice_state = SessionState::from_snapshot(alice.replicated()).expect("session state");
    assert_eq!(alice_state.total, 8);
    assert_eq!(alice_state.collected, 0);
    assert_eq!(alice_state.players, 2);
    assert!(!alice_state.won && !alice_state.lost);
    assert_eq!(
        alice
            .entity_component(bob_entity, net::PLAYER_CALLSIGN_COMPONENT)
            .and_then(ComponentValue::as_str),
        Some("BOB")
    );

    // Instance conversion: local player body is skipped, remote player and
    // world entities are included.
    let mut graph = trit_kernel::prelude::FrameGraph::new();
    let frame = graph
        .add_root("Universe", trit_kernel::prelude::FrameKind::Universe)
        .unwrap();
    let instances = snapshot_instances(alice.replicated(), frame, Some(1)).unwrap();
    assert!(
        instances
            .iter()
            .all(|instance| instance.id != alice_entity.get())
    );
    let bob_instance = instances
        .iter()
        .find(|instance| instance.id == bob_entity.get())
        .expect("remote player instance");
    assert_eq!(
        bob_instance.position.local_mm,
        trit_kernel::prelude::Vec3Mm::new(3_000, 1_600, -12_000)
    );
    assert_eq!(
        bob_instance.shape,
        Some(ShapeSpec::Box {
            half_mm: [300, 450, 300]
        })
    );
    // 18 renderable world entities + 2 players - local player = 19.
    assert_eq!(instances.len(), 19);

    // Alice predicts 31 bounded steps toward crystal 1 (camera z: -12000 ->
    // 3500). With 5 activation commands acknowledged, these are seq 6..=36.
    let mut last_seq = 6u64;
    for step in 1..=31i64 {
        let z = -12_000 + step * net::NET_MAX_STEP_MM;
        let command = SceneComponentCommand::SetComponent {
            entity: alice_entity,
            name: "transform".to_owned(),
            value: player_transform_value([0, 1_600, z], yaw_rotation_q30(0.0)).unwrap(),
        };
        last_seq = alice.predict_command(command).unwrap();
    }
    assert_eq!(last_seq, 37);
    assert_eq!(command_pending(&alice), 31);
    assert_eq!(
        alice
            .command_predictor()
            .unwrap()
            .state()
            .entity_components(alice_entity)
            .and_then(|components| components.get("transform"))
            .and_then(|value| Transform::from_component_value(value).ok())
            .map(|transform| transform.translation_mm),
        Some([0, 1_600, 3_500]),
        "predicted local transform immediately reflects all sent commands"
    );

    assert!(pump_until(&mut server, |server| {
        server.service.stats().inputs >= 43
            && server
                .service
                .client(alice_id)
                .is_some_and(|info| info.last_input_seq == 37)
    }));
    assert_eq!(
        server
            .service
            .runtime()
            .scene()
            .transform(alice_entity)
            .unwrap()
            .translation_mm,
        [0, 1_600, 3_500]
    );

    // Tick 2: authoritative pickup around the player entity despawns crystal 1
    // and mirrors collected=1 into session-state.
    let report = server.service.step_once().unwrap();
    assert_eq!(report.ticks, 1);
    assert!(!server.service.runtime().scene().contains(crystal1));
    assert!(pump_clients_until(
        &mut server,
        &mut [&mut alice, &mut bob],
        |clients| clients.iter().all(|client| client.tick() >= 2)
    ));
    for client in [&alice, &bob] {
        assert!(client.replicated().get(crystal1).is_none());
        let state = SessionState::from_snapshot(client.replicated()).expect("state");
        assert_eq!(state.collected, 1);
        assert_eq!(state.total, 8);
        assert_eq!(state.players, 2);
    }
    let bob_sees_alice = bob
        .entity_component(alice_entity, "transform")
        .and_then(|value| Transform::from_component_value(value).ok())
        .map(|transform| transform.translation_mm);
    assert_eq!(bob_sees_alice, Some([0, 1_600, 3_500]));

    // Alice's prediction reconciled cleanly.
    assert_eq!(alice.acked_input_seq(), 37);
    assert_eq!(command_pending(&alice), 0);
    let reconcile = *alice.last_command_reconcile().expect("reconcile");
    assert_eq!(reconcile.acked_seq, 37);
    assert_eq!(
        alice
            .command_predictor()
            .unwrap()
            .state()
            .entity_components(alice_entity)
            .and_then(|components| components.get("transform"))
            .and_then(|value| Transform::from_component_value(value).ok())
            .map(|transform| transform.translation_mm),
        Some([0, 1_600, 3_500])
    );

    // Bob tries to move Alice's entity via predicted command: server rejects,
    // Alice's authoritative transform is unchanged.
    let before = server
        .service
        .runtime()
        .scene()
        .transform(alice_entity)
        .unwrap()
        .translation_mm;
    let cheat = SceneComponentCommand::SetComponent {
        entity: alice_entity,
        name: "transform".to_owned(),
        value: player_transform_value([0, 1_600, 3_900], [0, 0, 0, Q30_ONE]).unwrap(),
    };
    assert_eq!(bob.predict_command(cheat).unwrap(), 7);
    assert!(pump_until(&mut server, |server| {
        server.service.stats().handler_failures >= 1
    }));
    assert!(pump_clients_until(
        &mut server,
        &mut [&mut bob],
        |clients| clients[0]
            .last_command_ack()
            .is_some_and(|ack| !ack.accepted && ack.seq == 7)
    ));
    let ack: Option<SceneCommandAck> = bob.last_command_ack().cloned();
    assert!(
        ack.as_ref()
            .is_some_and(|ack| !ack.accepted && ack.seq == 7)
    );
    assert_eq!(
        server
            .service
            .runtime()
            .scene()
            .transform(alice_entity)
            .unwrap()
            .translation_mm,
        before
    );

    // Bob sends an out-of-bounds command for his own entity: rejected.
    let bob_transform = server
        .service
        .runtime()
        .scene()
        .transform(bob_entity)
        .unwrap()
        .translation_mm;
    let out_of_bounds =
        trit_netsvc::encode_component_command(&SceneComponentCommand::SetComponent {
            entity: bob_entity,
            name: "transform".to_owned(),
            value: player_transform_value(
                [net::NET_ARENA_MM + 100, 1_600, bob_transform[2]],
                [0, 0, 0, Q30_ONE],
            )
            .unwrap(),
        })
        .unwrap();
    bob.send_input(out_of_bounds).unwrap();
    assert!(pump_until(&mut server, |server| {
        server.service.stats().handler_failures >= 2
    }));
    assert_eq!(
        server
            .service
            .runtime()
            .scene()
            .transform(bob_entity)
            .unwrap()
            .translation_mm,
        bob_transform
    );

    // Server-side snapshot tracker on Alice's snapshots produces the crystal
    // collection event exactly once.
    let mut tracker = SnapshotTracker::new();
    let mut old = ReplicationSnapshot::new(1);
    old.entities.insert(
        crystal1,
        BTreeMap::from([
            ("collectible".to_owned(), ComponentValue::Bool(true)),
            (
                "transform".to_owned(),
                player_transform_value([0, 1_600, 4_500], [0, 0, 0, Q30_ONE]).unwrap(),
            ),
        ]),
    );
    let session = SessionState::from_snapshot(alice.replicated());
    let events = tracker.update(&old, session.as_ref());
    assert!(events.loops_changed);
    assert!(events.collected_positions.is_empty());
    let events = tracker.update(alice.replicated(), session.as_ref());
    assert_eq!(events.collected_positions, vec![[0, 1_600, 4_500]]);

    // State entity component sanity: session-state carries the mirrored fields.
    let components = session_components(alice.replicated());
    assert_eq!(
        components.get(net::SESSION_PLAYERS_COMPONENT),
        Some(&ComponentValue::Int(2))
    );

    alice.disconnect().unwrap();
    bob.disconnect().unwrap();
    let _ = server.service.poll(Duration::from_millis(20));
    let stats = server.shutdown().unwrap();
    assert!(stats.ticks >= 2);
}

#[test]
fn net_client_wrapper_joins_predicts_udp_reconnects_and_reaps_players() {
    let _ = identity_and_cert();
    let mut options = manual_options(true);
    options.tick_interval_ns = SLICE_FIXED_STEP_NS;
    let mut server = net::bind_slice_server(&options).expect("bind realtime server");
    let addr = server.addr;
    let (cert_pem, _) = net::load_dev_pems().unwrap();
    let config = NetClientConfig::new(
        addr,
        "pilot",
        "PILOT",
        net::dev_psk_secret(),
        cert_pem,
        true,
    );
    let mut client = NetClient::connect(config).expect("spawn client worker");
    let deadline = Instant::now() + Duration::from_secs(10);
    let mut view = loop {
        let _ = server.pump(Duration::ZERO);
        let snapshot = client.snapshot();
        if snapshot.status == NetClientStatus::Joined
            && snapshot.local_entity.is_some()
            && snapshot
                .session_state
                .is_some_and(|state| state.players >= 1)
            && snapshot.acked_input_seq >= 6
        {
            break snapshot;
        }
        assert!(
            Instant::now() < deadline,
            "client did not join/receive local player: status={:?} detail={} error={:?}",
            snapshot.status,
            snapshot.detail,
            snapshot.last_error
        );
        thread::sleep(Duration::from_millis(5));
    };
    let local_entity = view.local_entity.unwrap();
    let client_id = view.client_id.unwrap();
    let session_token = view.session.unwrap();
    let state = view.session_state.unwrap();
    assert_eq!(state.total, 8);
    assert_eq!(state.collected, 0);
    assert_eq!(state.players, 1);
    assert!(!view.welcome_resumed);
    assert_eq!(view.commands_sent, 6);
    assert_eq!(view.acked_input_seq, 6);
    assert_eq!(view.mispredicts, 0);

    // Wait for the reliable UDP data plane handshake.
    let deadline = Instant::now() + Duration::from_secs(5);
    while !client.snapshot().udp_active {
        let _ = server.pump(Duration::from_millis(2));
        assert!(
            Instant::now() < deadline,
            "UDP handshake did not complete: view={:?} server_udp={}",
            client.snapshot().detail,
            server.service.udp_stats().handshakes
        );
        thread::sleep(Duration::from_millis(2));
    }
    view = client.snapshot();
    assert!(view.udp_active);
    assert!(view.detail.contains("udp"));
    assert_eq!(server.service.udp_stats().handshakes, 1);

    // Camera move: background worker subdivides the delta and sends predicted
    // transform commands; authoritative snapshot converges and prediction
    // matches.
    client.set_desired_pose([0, 1_600, -11_200], yaw_rotation_q30(0.0), 0);
    let deadline = Instant::now() + Duration::from_secs(6);
    loop {
        let _ = server.pump(Duration::ZERO);
        view = client.snapshot();
        if view.local_authoritative_mm == Some([0, 1_600, -11_200]) && view.commands_sent >= 8 {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "camera move did not converge: sent={} auth={:?} pred={:?} err={:?} detail={}",
            view.commands_sent,
            view.local_authoritative_mm,
            view.local_predicted_mm,
            view.last_command_error,
            view.detail
        );
        thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(view.local_predicted_mm, Some([0, 1_600, -11_200]));
    assert_eq!(view.mispredicts, 0);
    assert_eq!(view.acked_input_seq, view.commands_sent);
    assert_eq!(view.last_replayed_inputs, 0);
    assert!(!view.last_mispredicted);
    let instances = snapshot_instances(
        &view.replicated,
        {
            let mut graph = trit_kernel::prelude::FrameGraph::new();
            graph
                .add_root("Universe", trit_kernel::prelude::FrameKind::Universe)
                .unwrap()
        },
        Some(client_id),
    )
    .unwrap();
    assert!(instances.iter().all(|instance| instance.id != local_entity));
    assert_eq!(instances.len(), 18, "local player body is skipped");

    // Rotate: yaw-only rotation is accepted as a predicted transform command.
    client.set_desired_pose([0, 1_600, -11_200], yaw_rotation_q30(90.0), 90_000);
    let deadline = Instant::now() + Duration::from_secs(6);
    loop {
        let _ = server.pump(Duration::ZERO);
        view = client.snapshot();
        let rotated = view
            .replicated
            .get(EntityId::new(local_entity).unwrap())
            .and_then(|components| components.get("transform"))
            .and_then(|value| Transform::from_component_value(value).ok())
            .map(|transform| transform.rotation_q30);
        if rotated == Some(yaw_rotation_q30(90.0)) {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "yaw update did not converge: sent={} err={:?}",
            view.commands_sent,
            view.last_command_error
        );
        thread::sleep(Duration::from_millis(5));
    }

    // Lease reconnect: force a transport drop; the worker reconnects within
    // the lease and resumes the same client/session/player entity.
    client.request_reconnect();
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let _ = server.pump(Duration::ZERO);
        view = client.snapshot();
        if view.reconnect_count >= 1
            && view.status == NetClientStatus::Joined
            && view.welcome_resumed
            && view.local_entity == Some(local_entity)
        {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "lease reconnect did not resume: status={:?} detail={} reconnects={} resumed={} entity={:?} err={:?}",
            view.status,
            view.detail,
            view.reconnect_count,
            view.welcome_resumed,
            view.local_entity,
            view.last_error
        );
        thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(view.client_id, Some(client_id));
    assert_eq!(view.session, Some(session_token));
    assert_eq!(view.local_entity, Some(local_entity));
    assert!(server.service.stats().reconnects >= 1);

    // Shutdown the client cleanly; its session enters a lease and the player
    // entity stays until the lease expires. Use a short manual-tick server to
    // verify reaping without waiting 300 real ticks.
    client.shutdown();
    drop(client);
    let _ = server.pump(Duration::ZERO);
    let _ = server.shutdown();

    let mut manual = manual_options(false);
    manual.lease_ticks = 1;
    let mut server = net::bind_slice_server(&manual).expect("bind lease server");
    let addr = server.addr;
    let mut short = pump_while_connecting(&mut server, || {
        connect_client(
            net::load_dev_pems().unwrap().0.as_str(),
            addr,
            "alice",
            "ALICE",
        )
    });
    let short_slot = find_player_slot(short.replicated(), 1).expect("short client slot");
    for command in
        activation_commands(short_slot, 1, "ALICE", default_pose_at([0, 1_600, -12_000])).unwrap()
    {
        short.predict_command(command).unwrap();
    }
    assert!(pump_until(&mut server, |server| server
        .service
        .stats()
        .inputs
        >= 5));
    server.service.step_once().unwrap();
    assert!(pump_clients_until(
        &mut server,
        &mut [&mut short],
        |clients| clients[0].tick() >= 1
    ));
    let active_players = server
        .service
        .runtime()
        .scene()
        .entities()
        .into_iter()
        .filter(|id| {
            server
                .service
                .runtime()
                .scene()
                .entity(*id)
                .and_then(|entity| entity.component(net::PLAYER_OWNER_COMPONENT))
                .is_some()
        })
        .count();
    assert_eq!(active_players, 1);
    short.drop_transport();
    assert_eq!(short.state(), ClientState::Disconnected);
    assert!(pump_until(&mut server, |server| {
        server.service.stats().disconnected >= 1 && server.service.lease_count() >= 1
    }));
    // Tick past the 1-tick lease: the session expires and the player is reaped.
    server.service.step_once().unwrap();
    server.service.step_once().unwrap();
    let _ = net::reap_disconnected_players(&mut server.service);
    assert!(server.service.clients().is_empty());
    let players = server
        .service
        .runtime()
        .scene()
        .entities()
        .into_iter()
        .filter(|id| {
            server
                .service
                .runtime()
                .scene()
                .entity(*id)
                .and_then(|entity| entity.component(net::PLAYER_OWNER_COMPONENT))
                .is_some()
        })
        .count();
    assert_eq!(players, 0, "expired player entity must be reaped");
    let _ = server.shutdown();
}

#[test]
fn dedicated_server_binary_help_and_real_client_session() {
    let bin = env!("CARGO_BIN_EXE_trit-slice-server");
    let help = Command::new(bin).arg("--help").output().expect("run help");
    assert!(help.status.success());
    let stdout = String::from_utf8_lossy(&help.stdout);
    assert!(stdout.contains("trit-slice-server"), "{stdout}");
    assert!(stdout.contains("--shutdown-file"), "{stdout}");

    let probe = std::net::TcpListener::bind("127.0.0.1:0").expect("probe");
    let addr = probe.local_addr().unwrap();
    drop(probe);
    let mut child = Command::new(bin)
        .args([
            "--bind",
            &addr.to_string(),
            "--udp-bind",
            "127.0.0.1:0",
            "--max-ticks",
            "240",
            "--run-ms",
            "8000",
        ])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn trit-slice-server");
    let result = (|| -> Result<(), String> {
        // Wait for the server to accept and join through the real client stack.
        let cert_pem = net::load_dev_pems().unwrap().0;
        let mut client = None;
        let deadline = Instant::now() + Duration::from_secs(3);
        while client.is_none() {
            let connector =
                SecureConnector::new_with_config(&cert_pem, net::default_client_secure_config())
                    .unwrap();
            let credentials = AuthCredentials::new("pilot", net::dev_psk_secret()).unwrap();
            let config = SceneClientConfig {
                server_name: "localhost".to_owned(),
                connect_timeout: Duration::from_millis(500),
                command_prediction: Some(SceneComponentPredictionConfig::default()),
                ..SceneClientConfig::default()
            };
            match SceneClientService::connect(
                connector,
                addr,
                "PILOT",
                ClientAuth::Psk(credentials),
                config,
            ) {
                Ok(service) => {
                    client = Some(service);
                }
                Err(error) => {
                    if Instant::now() >= deadline {
                        return Err(format!("could not connect to dedicated server: {error}"));
                    }
                    thread::sleep(Duration::from_millis(25));
                }
            }
        }
        let mut client = client.unwrap();
        let client_id = client.client_id().unwrap().get();
        let slot = find_player_slot(client.replicated(), client_id).expect("dedicated slot");
        for command in activation_commands(
            slot,
            client_id,
            "PILOT",
            default_pose_at([0, 1_600, -12_000]),
        )
        .map_err(|error| error.to_string())?
        {
            client
                .predict_command(command)
                .map_err(|error| error.to_string())?;
        }
        let deadline = Instant::now() + Duration::from_secs(4);
        loop {
            let _ = client.poll(Duration::from_millis(10));
            let state = SessionState::from_snapshot(client.replicated());
            if client.tick() >= 3
                && state.is_some_and(|state| state.players >= 1 && state.total == 8)
            {
                break;
            }
            if Instant::now() >= deadline {
                return Err(format!(
                    "server session did not progress: tick={} state={:?}",
                    client.tick(),
                    SessionState::from_snapshot(client.replicated())
                ));
            }
        }
        let _ = client.disconnect();
        Ok(())
    })();
    let _ = child.kill();
    let _ = child.wait();
    if let Err(message) = result {
        panic!("dedicated server test failed: {message}");
    }

    // Shutdown file / graceful max-ticks exit path.
    let probe = std::net::TcpListener::bind("127.0.0.1:0").expect("probe2");
    let addr2 = probe.local_addr().unwrap();
    drop(probe);
    let child = Command::new(bin)
        .args([
            "--bind",
            &addr2.to_string(),
            "--max-ticks",
            "5",
            "--run-ms",
            "2000",
        ])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn short server");
    let output = child.wait_with_output().unwrap();
    assert!(
        output.status.success(),
        "short server exited with {}",
        output.status
    );
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains("closed=true"), "stdout: {stdout}");
}
