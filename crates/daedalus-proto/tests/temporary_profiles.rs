use daedalus_proto::hosts::TemporaryProfile;
use serde_json::json;

#[test]
fn rejects_ambiguous_names_credentials_and_broken_argument_lists() {
    for spec in [
        json!({"name":"Local","argv":["cat"]}),
        json!({"name":"example","argv":[]}),
        json!({"name":"example","argv":["cat","\0"]}),
        json!({"name":"example","argv":"cat"}),
        json!({"name":"example","argv":["cat"],"token":"secret"}),
        json!({"name":"example","argv":["cat"],"token_env":"DAEDALUS_AUTH_TOKEN"}),
    ] {
        let err = TemporaryProfile::register(&spec.to_string()).err().unwrap();
        assert!(!err.contains("secret"));
    }
}

#[cfg(unix)]
mod disposable {
    use super::*;
    use daedalus_proto::{
        PongInfo, ResponsePayload, ServerMessage, encode_frame,
        hosts::{HostDiagnostic, MachineEndpoint, diagnose_host},
        transport::IpcStream,
    };
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    #[tokio::test]
    async fn wsl_and_fly_preserve_each_argument_and_revoke_the_address() {
        for args in [
            vec![
                "--distribution",
                "Linux Box",
                "--exec",
                "socat",
                "-",
                "UNIX-CONNECT:/tmp/dev.sock",
            ],
            vec![
                "ssh",
                "console",
                "--app",
                "example",
                "-C",
                "socat - UNIX-CONNECT:/tmp/dev.sock",
            ],
            vec!["", "literal 'quotes'", "$HOME", "; echo unexpected", "a\\b"],
        ] {
            // Stand in for the transport executable and print its exact argv.
            let argv = [vec!["/usr/bin/printf", "%s\\0"], args.clone()].concat();
            let profile =
                TemporaryProfile::register(&json!({"name":"Fixture","argv":argv}).to_string())
                    .unwrap();
            let endpoint = profile.endpoint();
            let mut stream = IpcStream::connect(&endpoint).await.unwrap();
            let mut bytes = vec![];
            stream.read_to_end(&mut bytes).await.unwrap();
            assert_eq!(bytes, format!("{}\0", args.join("\0")).as_bytes());
            drop(profile);
            assert_eq!(
                IpcStream::connect(&endpoint).await.unwrap_err().kind(),
                std::io::ErrorKind::NotFound
            );
        }
    }

    #[tokio::test]
    async fn sandbox_stream_round_trips_bytes_and_cancels_a_blocked_transport() {
        let profile =
            TemporaryProfile::register(r#"{"name":"Sandbox","argv":["/bin/cat"]}"#).unwrap();
        let mut stream = IpcStream::connect(&profile.endpoint()).await.unwrap();
        stream.write_all(b"\0\xff").await.unwrap();
        let mut reply = [0; 2];
        stream.read_exact(&mut reply).await.unwrap();
        assert_eq!(reply, [0, 255]);
        let IpcStream::Process(child) = &stream else {
            panic!()
        };
        let pid = nix::unistd::Pid::from_raw(child.id() as i32);
        drop(stream);
        for _ in 0..100 {
            if nix::sys::signal::kill(pid, None) == Err(nix::errno::Errno::ESRCH) {
                return;
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
        panic!("Transport still alive after cancellation");
    }

    #[tokio::test]
    async fn sandbox_declaring_an_incompatible_action_protocol_fails_handshake() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("sandbox reply");
        let reply = ServerMessage::Response {
            id: 2,
            result: Ok(ResponsePayload::Pong(PongInfo {
                action_api_version: Some(u32::MAX),
                ..Default::default()
            })),
        };
        std::fs::write(&path, encode_frame(&reply).unwrap()).unwrap();
        let profile = TemporaryProfile::register(
            &json!({"name":"Sandbox","argv":["/bin/cat",path,"-"]}).to_string(),
        )
        .unwrap();
        let host = MachineEndpoint {
            id: profile.id(),
            endpoint: profile.endpoint(),
            token: None,
        };
        assert!(matches!(
            diagnose_host(&host).await,
            Err(HostDiagnostic::Incompatible(_))
        ));
    }
}
