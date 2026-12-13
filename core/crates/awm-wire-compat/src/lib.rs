//! The newest frozen SDK release (`prev`) and the dev SDK speak one mesh wire: each wire type
//! reads the other's output, each signs what the other verifies, and both name sockets alike.
//! `vectors.json` holds the cases; `test/sdk/test_wire.py` checks the Python SDKs on them too.
#![cfg(test)]

use serde::{de::DeserializeOwned, Serialize};
use serde_json::Value;

fn vectors() -> Value {
    serde_json::from_str(include_str!("../vectors.json")).unwrap()
}

fn s(v: &Value) -> String {
    v.as_str().unwrap().to_string()
}

fn through<T: Serialize + DeserializeOwned>(v: &Value) -> Value {
    serde_json::to_value(serde_json::from_value::<T>(v.clone()).unwrap_or_else(|e| panic!("{e}: {v}"))).unwrap()
}

/// `part` is `full` less only keys named in `newer`: what an SDK that predates them drops.
fn covers(full: &Value, part: &Value, newer: &[String]) -> bool {
    match (full, part) {
        (Value::Object(f), Value::Object(p)) => {
            p.keys().all(|k| f.contains_key(k))
                && f.iter().all(|(k, fv)| match p.get(k) {
                    Some(pv) => covers(fv, pv, newer),
                    None => newer.contains(k),
                })
        }
        (Value::Array(f), Value::Array(p)) => f.len() == p.len() && f.iter().zip(p).all(|(f, p)| covers(f, p, newer)),
        _ => full == part,
    }
}

fn agree<Dev: Serialize + DeserializeOwned, Prev: Serialize + DeserializeOwned>(name: &str, g: &Value) {
    let newer: Vec<String> = serde_json::from_value(g["newer"].clone()).unwrap();
    let cases = g["types"][name].as_array().unwrap_or_else(|| panic!("no vectors for {name}"));
    assert!(!cases.is_empty(), "no vectors for {name}");
    for v in cases {
        let dev = through::<Dev>(v);
        assert_eq!(&dev, v, "{name}: dev does not round-trip");
        let prev = through::<Prev>(v);
        assert!(covers(v, &prev, &newer), "{name}: prev reads {v}\nas {prev}");
        assert_eq!(through::<Prev>(&dev), prev, "{name}: prev reads dev's output otherwise");
        assert_eq!(through::<Dev>(&prev), prev, "{name}: dev does not round-trip prev's output");
        assert_eq!(through::<Prev>(&prev), prev, "{name}: prev does not round-trip");
    }
}

#[test]
fn every_wire_type_reads_the_other_sdks_output() {
    use awm_proto::{mesh as d, wire as dw};
    use prev_proto::{mesh as p, wire as pw};
    let g = vectors();
    agree::<d::Hello, p::Hello>("Hello", &g);
    agree::<d::CallBody, p::CallBody>("CallBody", &g);
    agree::<d::SessionBody, p::SessionBody>("SessionBody", &g);
    agree::<d::EmitBody, p::EmitBody>("EmitBody", &g);
    agree::<d::Reply, p::Reply>("Reply", &g);
    agree::<d::Link, p::Link>("Link", &g);
    agree::<d::Identity, p::Identity>("Identity", &g);
    agree::<dw::Caller, pw::Caller>("Caller", &g);
    agree::<d::CallerList, p::CallerList>("CallerList", &g);
    agree::<d::BuildState, p::BuildState>("BuildState", &g);
    agree::<d::Entry, p::Entry>("Entry", &g);
    agree::<d::NodeCatalogue, p::NodeCatalogue>("NodeCatalogue", &g);
    agree::<d::Catalogue, p::Catalogue>("Catalogue", &g);
}

#[test]
fn a_hello_signed_by_one_sdk_is_admitted_by_the_other() {
    let g = vectors();
    let (seed, h) = (s(&g["keys"]["plugin"]), &g["hello"]);
    let (dk, pk) = (awm_trust::mesh::Key::from_seed(&seed).unwrap(), prev_trust::mesh::Key::from_seed(&seed).unwrap());
    assert_eq!(dk.public(), pk.public());
    let body = s(&h["body"]);
    let (node, plugin, to, ts, nonce) = (s(&h["node"]), s(&h["plugin"]), s(&h["to"]), h["ts"].as_i64().unwrap(), s(&h["nonce"]));
    let dt = awm_proto::mesh::Hello::signed_text(&node, &plugin, &to, awm_proto::mesh::Op::Call, ts, &nonce, &awm_trust::mesh::sha256_hex(body.as_bytes()));
    let pt = prev_proto::mesh::Hello::signed_text(&node, &plugin, &to, prev_proto::mesh::Op::Call, ts, &nonce, &prev_trust::mesh::sha256_hex(body.as_bytes()));
    assert_eq!(dt, pt);
    assert_eq!(dk.sign(&dt), pk.sign(&pt));

    let callers = serde_json::json!({"service": to, "callers": [{"node": node, "plugin": plugin, "key": dk.public(), "verbs": ["get"]}]});
    let from_dev = serde_json::to_value(awm_trust::mesh::hello(&dk, &node, &plugin, &to, awm_proto::mesh::Op::Call, &body)).unwrap();
    let from_prev = serde_json::to_value(prev_trust::mesh::hello(&pk, &node, &plugin, &to, prev_proto::mesh::Op::Call, &body)).unwrap();
    for hello in [&from_dev, &from_prev] {
        let admitted = prev_trust::mesh::admit(
            &serde_json::from_value(hello.clone()).unwrap(),
            &body,
            &to,
            &serde_json::from_value(callers.clone()).unwrap(),
            prev_proto::mesh::Asked::Verb("get"),
            &Default::default(),
        );
        assert_eq!(admitted, Ok(()), "prev admits {hello}");
        let admitted = awm_trust::mesh::admit(
            &serde_json::from_value(hello.clone()).unwrap(),
            &body,
            &to,
            &serde_json::from_value(callers.clone()).unwrap(),
            awm_proto::mesh::Asked::Verb("get"),
            &Default::default(),
        );
        assert_eq!(admitted, Ok(()), "dev admits {hello}");
    }
}

/// Sign the chain's links in turn, each by `dev` or `prev` as `by` says, as JSON.
fn sign_chain(g: &Value, by: [bool; 2]) -> Value {
    let mut links: Vec<Value> = g["chain"]["links"].as_array().unwrap().clone();
    for i in 0..links.len() {
        if i > 0 {
            let before = links[i - 1].clone();
            links[i]["prev"] = if by[i] {
                awm_trust::mesh::link_hash(&serde_json::from_value(before).unwrap())
            } else {
                prev_trust::mesh::link_hash(&serde_json::from_value(before).unwrap())
            }
            .into();
        }
        let seed = s(&g["keys"][links[i]["signer"].as_str().unwrap()]);
        links[i] = if by[i] {
            serde_json::to_value(awm_trust::mesh::sign_link(&awm_trust::mesh::Key::from_seed(&seed).unwrap(), serde_json::from_value(links[i].clone()).unwrap())).unwrap()
        } else {
            serde_json::to_value(prev_trust::mesh::sign_link(&prev_trust::mesh::Key::from_seed(&seed).unwrap(), serde_json::from_value(links[i].clone()).unwrap())).unwrap()
        };
    }
    links.into()
}

#[test]
fn a_chain_either_sdk_signs_checks_with_the_other() {
    let g = vectors();
    let c = &g["chain"];
    let keys: Value = ["mizar", "altair"].iter().map(|n| (n.to_string(), awm_trust::mesh::Key::from_seed(&s(&g["keys"][n])).unwrap().public().into())).collect::<serde_json::Map<_, _>>().into();
    let (from, caller, callee, now) = (s(&c["from_node"]), s(&c["caller"]), s(&c["callee"]), c["now"].as_i64().unwrap());
    let reference = sign_chain(&g, [true, true]);
    for by in [[true, true], [true, false], [false, true], [false, false]] {
        let chain = sign_chain(&g, by);
        assert_eq!(chain, reference, "{by:?}: the SDKs sign the chain differently");
        let identity = c["links"][1]["identity"].clone();
        let dev = awm_trust::mesh::check_chain(&serde_json::from_value::<Vec<_>>(chain.clone()).unwrap(), &serde_json::from_value(keys.clone()).unwrap(), &from, &caller, &callee, now);
        assert_eq!(dev, Ok(identity.clone()), "dev checks the chain signed {by:?}");
        let prev = prev_trust::mesh::check_chain(&serde_json::from_value::<Vec<_>>(chain.clone()).unwrap(), &serde_json::from_value(keys.clone()).unwrap(), &from, &caller, &callee, now);
        assert_eq!(prev, Ok(identity), "prev checks the chain signed {by:?}");
        let late = prev_trust::mesh::check_chain(&serde_json::from_value::<Vec<_>>(chain).unwrap(), &serde_json::from_value(keys.clone()).unwrap(), &from, &caller, &callee, now + 1000);
        assert_eq!(late, Err(prev_trust::mesh::ChainError::Expired));
    }
}

#[test]
fn both_sdks_name_and_parse_sockets_and_instances_alike() {
    use awm_proto::mesh as d;
    use prev_proto::mesh as p;
    let g = vectors();
    let builds = [(d::Build::Stable, p::Build::Stable), (d::Build::Experimental, p::Build::Experimental)];
    for service in g["sockets"]["services"].as_array().unwrap().iter().map(s) {
        for (db, pb) in builds {
            assert_eq!(db.as_str(), pb.as_str());
            let name = d::socket_name(&service, db);
            assert_eq!(name, p::socket_name(&service, pb));
            assert_eq!(d::parse_socket_name(&name).map(|(s, b)| (s, b.as_str())), Some((service.as_str(), db.as_str())));
            assert_eq!(p::parse_socket_name(&name).map(|(s, b)| (s, b.as_str())), Some((service.as_str(), db.as_str())));
            let inst = d::instance(&service, db);
            assert_eq!(inst, p::instance(&service, pb));
            let (ds, dbuild) = d::instance_parts(&inst);
            let (ps, pbuild) = p::instance_parts(&inst);
            assert_eq!((ds, dbuild.as_str()), (ps, pbuild.as_str()));
            assert_eq!((ds, dbuild.as_str()), (service.as_str(), db.as_str()));
        }
    }
    for bad in g["sockets"]["bad"].as_array().unwrap().iter().map(s) {
        assert_eq!(d::parse_socket_name(&bad), None, "{bad}");
        assert_eq!(p::parse_socket_name(&bad), None, "{bad}");
    }
}
