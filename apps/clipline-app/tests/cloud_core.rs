use boa_engine::{Context, Source};
use std::fs;
use std::path::Path;

fn context() -> Context {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("ui/cloud-core.js");
    let source = fs::read_to_string(path).expect("read ui/cloud-core.js");
    let mut context = Context::default();
    context
        .eval(Source::from_bytes(&source))
        .expect("cloud-core.js evaluates without DOM or Tauri globals");
    context
}

#[test]
fn new_upload_progress_defaults_to_unlisted_and_preserves_explicit_visibility() {
    let mut context = context();
    assert_eq!(
        eval(
            &mut context,
            "JSON.stringify([\
                CloudCore.reconcileUploadProgress().record.visibility,\
                CloudCore.reconcileUploadProgress({}, {}, '').record.visibility,\
                CloudCore.reconcileUploadProgress({ visibility: 'private' }).record.visibility,\
                CloudCore.reconcileUploadProgress({}, {}, 'public').record.visibility\
            ])"
        ),
        r#"["unlisted","unlisted","private","public"]"#
    );
}

#[test]
fn processing_does_not_offer_a_link_before_cloud_reports_ready() {
    let mut ctx = context();
    assert_eq!(eval(&mut ctx, r#"
        const pending = { remote_clip_id: 'remote', visibility: 'public',
            remote_url: 'https://example.test/c/not-ready', upload_status: 'uploaded_processing' };
        CloudCore.shareUrl(pending)
    "#), "");
    assert_eq!(eval(&mut ctx, r#"
        CloudCore.processing({...pending, error: 'cloud upload completed, but checking cloud processing failed: HTTP client error'})
            && !CloudCore.processing({...pending, error: 'visibility update failed'})
    "#), "true");
}

#[test]
fn retry_with_different_audio_replaces_the_same_path_before_late_completion() {
    let mut ctx = context();
    let result = eval(&mut ctx, concat!(include_str!("../ui/gallery-window-core.js"), "\n",
        include_str!("../ui/cloud.js"), r#"
        const failed = {local_clip_id:'old', remote_clip_id:'first', path:'C:/Clips/ONE.mp4', upload_status:'failed'};
        const currentSettings = {cloud:{host_url:'host', uploads:{old:failed, other:{path:'C:/clips/two.mp4'}}}};
        const retry = {local_clip_id:'retry', remote_clip_id:'second', path:'c:/clips/one.mp4',
            upload_status:'uploaded_processing', updated_at_unix:5};
        const currentClip = null, cloudClipsLoaded = false, cloudClipsLoading = false;
        let cloudClipsCache = [];
        const renderClips = () => {}, syncUploadClipButton = () => {};
        upsertCloudUploadRecord(retry);
        applyCloudUploadSettlement({account_key:cloudAccountKey(), record:{...retry,
            upload_status:'uploaded_public', visibility:'unlisted', remote_url:'https://example.test/second'}});
        JSON.stringify([Object.keys(currentSettings.cloud.uploads), cloudShareUrl(cloudUploadRecordForPath(failed.path))])
    "#));
    assert_eq!(result, r#"[["other","retry"],"https://example.test/second"]"#);
}

#[test]
fn delayed_ready_updates_the_matching_gallery_and_viewer_once_without_copying() {
    let mut ctx = context();
    let result = eval(&mut ctx, concat!(include_str!("../ui/cloud.js"), r#"
        const pending = { path: 'clip.mp4', local_clip_id: 'local', remote_clip_id: 'remote',
            upload_status: 'uploaded_processing', visibility: 'public', updated_at_unix: 1 };
        const currentSettings = {cloud: {host_url:'host', uploads: {local: pending}}};
        const GalleryWindowCore = {clipPathKey: path => path};
        const currentClip = {cloud_remote_clip_id: 'remote'};
        let cloudClipsCache = [{...pending, title: 'My clip'}], cloudClipsLoading = false, cloudClipsLoaded = true;
        let cards = 0, buttons = 0, action = '', copies = 0;
        const renderClips = () => cards++, syncUploadClipButton = () => buttons++;
        const deckStatusAccountKey = cloudAccountKey();
        const $ = () => ({textContent: "Uploaded — processing"});
        const setDeckStatus = () => {}, setDeckStatusAction = label => action = label;
        const invoke = command => { if (command === 'copy_text_to_clipboard') copies++; };
        processingStatusId = 'remote';
        const record = {...pending, upload_status: 'uploaded_public', updated_at_unix: 2,
            remote_url: 'https://example.test/c/ready', visibility: 'unlisted'};
        const event = {account_key: cloudAccountKey(), record};
        applyCloudUploadSettlement({...event, account_key: 'old'});
        applyCloudUploadSettlement({...event, record: {...record, remote_clip_id: 'older'}});
        const untouched = cloudUploadRecordForPath('clip.mp4') === pending;
        applyCloudUploadSettlement(event);
        applyCloudUploadSettlement(event);
        JSON.stringify([untouched, cards, buttons, action, copies, cloudClipsCache[0].title,
            currentClip.cloud_remote_url, cloudShareUrl(cloudUploadRecordForPath('clip.mp4'))])
    "#));
    assert_eq!(result, r#"[true,1,1,"Copy link",0,"My clip","https://example.test/c/ready","https://example.test/c/ready"]"#);
}

#[test]
fn queued_upload_progress_from_another_account_is_ignored() {
    let mut context = context();
    let main =
        fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("ui/main.js")).unwrap();
    let handler = main
        .split("listen(\"cloud-upload-progress\", (e) => {")
        .nth(1)
        .unwrap()
        .split("\n});")
        .next()
        .unwrap();
    context
        .eval(Source::from_bytes(&format!(
            "let applied = 0; const cloudAccountKey = () => 'host|b|credential-b';\n\
         const upsertCloudProgress = () => {{ applied++; return {{renderRequired: false}}; }};\n\
         const onProgress = (e) => {{{handler}}};"
        )))
        .unwrap();
    assert_eq!(
        eval(
            &mut context,
            "onProgress({payload: {account_key: 'host|a|credential-a'}});\
         onProgress({payload: {account_key: 'host|b|credential-b'}}); applied"
        ),
        "1"
    );
}

#[test]
fn deferred_upload_feedback_keeps_its_account() {
    let mut context = context();
    let core =
        fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("ui/app-core.js")).unwrap();
    let feedback = core
        .split("function showPostRefreshFeedback(")
        .nth(1)
        .unwrap()
        .split("function clipDuration()")
        .next()
        .unwrap();
    let source = format!("let key = 'account-a'; const cloudAccountKey = () => key;\n\
        var pendingPostRefreshFeedback = null; let errorNode = {{textContent: ''}};\n\
        const $ = () => errorNode; let notices = []; const setNotice = text => notices.push(text);\n\
        function showPostRefreshFeedback({feedback}");
    context.eval(Source::from_bytes(&source)).unwrap();
    assert_eq!(eval(&mut context,
        "finishPostRefreshFeedback(false, {accountKey: key, error: 'A failed', notice: 'A finished'});\
         key = 'account-b'; flushDeferredPostRefreshFeedback();\
         JSON.stringify([errorNode.textContent, notices])"), "[\"\",[]]");
    assert_eq!(
        eval(
            &mut context,
            "key = 'account-a';\
         finishPostRefreshFeedback(false, {accountKey: key, error: 'A failed'});\
         key = 'account-b';\
         finishPostRefreshFeedback(false, {accountKey: key, notice: 'B finished'});\
         flushDeferredPostRefreshFeedback();\
         JSON.stringify([errorNode.textContent, notices])"
        ),
        "[\"\",[\"B finished\"]]"
    );
}

fn eval(context: &mut Context, expression: &str) -> String {
    context
        .eval(Source::from_bytes(expression))
        .unwrap_or_else(|error| panic!("eval `{expression}`: {error}"))
        .to_string(context)
        .expect("stringify result")
        .to_std_string_escaped()
}

#[test]
fn request_gate_rejects_superseded_and_invalidated_requests() {
    let mut context = context();
    assert_eq!(
        eval(
            &mut context,
            "const gate = CloudCore.createRequestGate();\
             const first = gate.begin('host|user-a|credential-a');\
             const second = gate.begin('host|user-a|credential-a');\
             JSON.stringify([\
               gate.isCurrent(first, 'host|user-a|credential-a'),\
               gate.isCurrent(second, 'host|user-a|credential-a'),\
               gate.isCurrent(second, 'host|user-b|credential-b'),\
               gate.invalidate(),\
               gate.isCurrent(second, 'host|user-a|credential-a')\
             ])",
        ),
        "[false,true,false,3,false]"
    );
}

#[test]
fn account_change_invalidation_preserves_replacement_request_ownership() {
    let mut context = context();
    assert_eq!(
        eval(
            &mut context,
            "const gate = CloudCore.createRequestGate();\
             const first = gate.begin('host|user-a|credential-a');\
             gate.invalidate();\
             const replacement = gate.begin('host|user-b|credential-b');\
             JSON.stringify([\
               gate.isCurrent(first, 'host|user-a|credential-a'),\
               gate.isCurrent(first, 'host|user-b|credential-b'),\
               gate.isCurrent(replacement, 'host|user-b|credential-b')\
             ])",
        ),
        "[false,false,true]"
    );
}

#[test]
fn account_key_is_stable_and_account_scoped() {
    let mut context = context();
    assert_eq!(
        eval(
            &mut context,
            "CloudCore.accountKey({\
               host_url: 'https://clips.example',\
               connected_user_id: 'user-7',\
               credential_target: 'credential-7'\
             })",
        ),
        "https://clips.example|user-7|credential-7"
    );
}

#[test]
fn backend_cloud_merge_preserves_draft_preferences_and_unrelated_settings() {
    let mut context = context();
    assert_eq!(
        eval(
            &mut context,
            "const draft = { replay_window_s: 91, audio: { mic_enabled: true }, cloud: {\
               host_url: 'https://old.example', connected_user_id: 'old-user',\
               connected_username: 'old-name', connected_display_name: null,\
               credential_target: 'old-credential', public_url: null,\
               default_visibility: 'unlisted', delete_local_after_upload: true,\
               auto_upload_rules: false, uploads: { old: { path: 'old.mp4' } }\
             } };\
             const backend = { cloud: {\
               host_url: 'https://new.example', connected_user_id: 'new-user',\
               connected_username: 'new-name', connected_display_name: 'New Name',\
               credential_target: 'new-credential', public_url: 'https://clips.example',\
               default_visibility: 'private', delete_local_after_upload: false,\
               auto_upload_rules: true, uploads: { fresh: { path: 'fresh.mp4' } }\
             } };\
             const merged = CloudCore.mergeBackendCloudSettings(draft, backend);\
             JSON.stringify({\
               replay_window_s: merged.replay_window_s, audio: merged.audio,\
               cloud: merged.cloud, uploadsCloned: merged.cloud.uploads !== backend.cloud.uploads\
             })",
        ),
        r#"{"replay_window_s":91,"audio":{"mic_enabled":true},"cloud":{"host_url":"https://new.example","connected_user_id":"new-user","connected_username":"new-name","connected_display_name":"New Name","credential_target":"new-credential","public_url":"https://clips.example","default_visibility":"unlisted","delete_local_after_upload":true,"auto_upload_rules":false,"uploads":{"fresh":{"path":"fresh.mp4"}}},"uploadsCloned":true}"#
    );
}

#[test]
fn plain_http_confirmation_requires_checked_exact_origin() {
    let mut context = context();
    assert_eq!(
        eval(
            &mut context,
            "JSON.stringify([\
               CloudCore.plainHttpConfirmed('http://clips.local', 'http://clips.local', true),\
               CloudCore.plainHttpConfirmed('http://clips.local', 'http://clips.local', false),\
               CloudCore.plainHttpConfirmed('http://clips.local', 'http://other.local', true),\
               CloudCore.plainHttpConfirmed('http://clips.local:8080', 'http://clips.local', true),\
               CloudCore.plainHttpConfirmed('', '', true)\
             ])",
        ),
        "[true,false,false,false,false]"
    );
}

#[test]
fn remote_identity_and_public_shareability_are_independent() {
    let mut context = context();
    assert_eq!(
        eval(
            &mut context,
            "const privateClip = {\
               remote_clip_id: 'remote-private', remote_url: null,\
               visibility: 'private', upload_status: 'uploaded_private'\
             };\
             const publicClip = {\
               remote_clip_id: 'remote-public', remote_url: 'https://clips.example/c/c_public',\
               visibility: 'public', upload_status: 'uploaded_public'\
             };\
             const unlistedClip = {\
               remote_clip_id: 'remote-unlisted', remote_url: 'https://clips.example/c/c_hidden',\
               visibility: 'unlisted', upload_status: 'uploaded_public'\
             };\
             const processingClip = {\
               remote_clip_id: 'remote-processing', remote_url: null,\
               visibility: 'public', upload_status: 'uploaded_processing'\
             };\
             JSON.stringify({\
               privateUploaded: CloudCore.recordUploaded(privateClip),\
               privateShare: CloudCore.shareUrl(privateClip),\
               publicShare: CloudCore.shareUrl(publicClip),\
               unlistedShare: CloudCore.shareUrl(unlistedClip),\
               processingUploaded: CloudCore.recordUploaded(processingClip),\
               processingShare: CloudCore.shareUrl(processingClip)\
             })",
        ),
        r#"{"privateUploaded":true,"privateShare":"","publicShare":"https://clips.example/c/c_public","unlistedShare":"https://clips.example/c/c_hidden","processingUploaded":true,"processingShare":""}"#
    );
}

#[test]
fn upload_progress_reconciliation_distinguishes_bytes_from_card_state() {
    let mut context = context();
    assert_eq!(
        eval(
            &mut context,
            "const current = {\
               local_clip_id: 'local-1', path: 'C:/Clips/one.mp4',\
               remote_clip_id: 'remote-1', remote_url: 'https://clips/remote-1',\
               visibility: 'private', upload_status: 'uploading', error: null,\
               updated_at_unix: 100\
             };\
             const bytes = CloudCore.reconcileUploadProgress(current, {\
               local_clip_id: 'local-1', path: 'C:/Clips/one.mp4',\
               remote_clip_id: 'remote-1', remote_url: 'https://clips/remote-1',\
               upload_status: 'uploading', received_size_bytes: 500, file_size_bytes: 1000\
             }, 'unlisted', 200);\
             const processing = CloudCore.reconcileUploadProgress(bytes.record, {\
               local_clip_id: 'local-1', upload_status: 'processing'\
             }, 'unlisted', 201);\
             JSON.stringify({ bytes, processing })",
        ),
        r#"{"bytes":{"record":{"local_clip_id":"local-1","path":"C:/Clips/one.mp4","remote_clip_id":"remote-1","remote_url":"https://clips/remote-1","visibility":"private","upload_status":"uploading","error":null,"updated_at_unix":100},"renderRequired":false},"processing":{"record":{"local_clip_id":"local-1","path":"C:/Clips/one.mp4","remote_clip_id":"remote-1","remote_url":"https://clips/remote-1","visibility":"private","upload_status":"processing","error":null,"updated_at_unix":201},"renderRequired":true}}"#
    );
}

#[test]
fn byte_progress_burst_never_requests_gallery_rebuild() {
    let mut context = context();
    assert_eq!(
        eval(
            &mut context,
            "let record = {\
               local_clip_id: 'local-1', path: 'C:/Clips/one.mp4',\
               remote_clip_id: 'remote-1', remote_url: 'https://clips/remote-1',\
               visibility: 'private', upload_status: 'uploading', error: null,\
               updated_at_unix: 100\
             };\
             let renders = 0;\
             for (let i = 1; i <= 500; i += 1) {\
               const update = CloudCore.reconcileUploadProgress(record, {\
                 local_clip_id: 'local-1', path: 'C:/Clips/one.mp4',\
                 remote_clip_id: 'remote-1', remote_url: 'https://clips/remote-1',\
                 upload_status: 'uploading', received_size_bytes: i, file_size_bytes: 500\
               }, 'private', 100 + i);\
               record = update.record;\
               if (update.renderRequired) renders += 1;\
             }\
             JSON.stringify({ renders, updated: record.updated_at_unix })",
        ),
        r#"{"renders":0,"updated":100}"#
    );
}

#[test]
fn upload_identity_error_and_terminal_transitions_render_immediately() {
    let mut context = context();
    assert_eq!(
        eval(
            &mut context,
            "const first = CloudCore.reconcileUploadProgress({}, {\
               local_clip_id: 'local-1', path: 'C:/Clips/one.mp4', upload_status: 'queued'\
             }, 'private', 10);\
             const remote = CloudCore.reconcileUploadProgress(first.record, {\
               local_clip_id: 'local-1', remote_clip_id: 'remote-1',\
               remote_url: 'https://clips/remote-1', upload_status: 'uploading'\
             }, 'private', 11);\
             const failed = CloudCore.reconcileUploadProgress(remote.record, {\
               local_clip_id: 'local-1', upload_status: 'failed', error: 'network lost'\
             }, 'private', 12);\
             const uploaded = CloudCore.reconcileUploadProgress(failed.record, {\
               local_clip_id: 'local-1', upload_status: 'uploaded_private', error: null\
             }, 'private', 13);\
             JSON.stringify([\
               first.renderRequired, remote.renderRequired, failed.renderRequired,\
               uploaded.renderRequired, uploaded.record.updated_at_unix, uploaded.record.error\
             ])",
        ),
        "[true,true,true,true,13,null]"
    );
}
