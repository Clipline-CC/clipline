//! Folder behavior: the pure rules in `ui/folder-core.js`, and the Library
//! functions that decide which clips and folders are listed.
use boa_engine::{Context, Source};

fn context() -> Context {
    let mut ctx = Context::default();
    ctx.eval(Source::from_bytes(
        "function $(id) { return {addEventListener() {}}; } var document = {addEventListener() {}};",
    ))
    .unwrap();
    for source in [
        include_str!("../ui/gallery-window-core.js"),
        include_str!("../ui/gallery-search-core.js"),
        include_str!("../ui/folder-core.js"),
        include_str!("../ui/library.js"),
        include_str!("../ui/library-cards.js"),
        include_str!("../ui/library-gallery.js"),
        include_str!("../ui/library-folders.js"),
    ] {
        ctx.eval(Source::from_bytes(source)).unwrap();
    }
    ctx.eval(Source::from_bytes(
        r#"
        var openFolderName = '', gallerySearch = '', gallerySearchToken = null;
        var gallerySort = 'new', galleryGroup = 'none';
        var galleryFilters = GallerySearchCore.initialQuickFilters();
        function clipKind(c) { return c.kind || 'replay'; }
        function clipMarkers(c) { return c.markers || []; }
        function clipDisplayTitle(c) { return c.title || ''; }
        function clip(path, folder, order, extra) {
            return { path, name: path, modified_unix: 1, size_mb: 1, duration_s: 10,
                group: folder ? { name: folder, order } : null, ...extra };
        }
        function listed() {
            const folders = localFolders();
            const view = localGalleryItems(folders, activeFolder(folders));
            return [...view.clips.map((c) => c.path), ...view.cards.map((f) => '[' + f.name + ']')].join(' ');
        }
        var foldersCache = [
            { name: 'Aces', pinned: true, favorite: true, created_unix: 5 },
            { name: 'Empty', pinned: false, favorite: false, created_unix: 7 },
        ];
        var clipsCache = [
            clip('loose', null), clip('two', 'Aces', 1, { favorite: true }), clip('one', 'Aces', 0),
            clip('export', 'Aces', 2, { kind: 'compilation' }), clip('old', 'Old group', 0),
        ];
    "#,
    ))
    .unwrap();
    ctx
}

fn eval(ctx: &mut Context, source: &str) -> String {
    ctx.eval(Source::from_bytes(source))
        .unwrap()
        .to_string(ctx)
        .unwrap()
        .to_std_string_escaped()
}

#[test]
fn clips_in_folders_leave_the_library_and_pinned_folders_are_on_the_shelf() {
    let mut ctx = context();
    assert_eq!(eval(&mut ctx, "listed()"), "loose [Empty]");
    assert_eq!(eval(&mut ctx, "foldersCache[0].pinned = false; listed()"), "loose [Aces] [Empty]");
}

#[test]
fn an_open_folder_lists_its_clips_in_their_own_order() {
    let mut ctx = context();
    assert_eq!(eval(&mut ctx, "openFolderName = 'aces'; listed()"), "one two export");
    // The Library filters don't carry over. Its search does work inside.
    assert_eq!(eval(&mut ctx, "galleryFilters.kind = 'trim'; listed()"), "one two export");
    assert_eq!(eval(&mut ctx, "gallerySearch = 'tw'; listed()"), "two");
}

#[test]
fn searching_and_filtering_find_clips_inside_folders() {
    let mut ctx = context();
    assert_eq!(eval(&mut ctx, "gallerySearch = 'o'; listed()"), "loose two one export old [Old group]");
    assert_eq!(eval(&mut ctx, "gallerySearch = 'aces'; listed()"), "[Aces]");
    assert_eq!(eval(&mut ctx, "gallerySearch = ''; galleryFilters.favorite = true; listed()"), "two [Aces]");
    assert_eq!(
        eval(&mut ctx, "galleryFilters = GallerySearchCore.applyQuickChip(null, 'folder'); listed()"),
        "[Aces] [Empty] [Old group]"
    );
}

#[test]
fn an_old_group_becomes_a_pinned_folder_that_is_not_protected() {
    let mut ctx = context();
    assert_eq!(
        eval(&mut ctx, "const old = FolderCore.find(localFolders(), ' OLD GROUP '); [old.name, old.pinned, old.favorite].join()"),
        "Old group,true,false"
    );
}

#[test]
fn folder_cards_sort_with_clips_and_keep_mixed_games_apart() {
    let mut ctx = context();
    assert_eq!(
        eval(
            &mut ctx,
            r#"
            clipsCache = [
                clip('a', 'Mix', 0, { size_mb: 5, modified_unix: 30, game: { name: 'League' } }),
                clip('b', 'Mix', 1, { size_mb: 6, modified_unix: 20, game: { name: 'osu!' } }),
                clip('c', null, 0, { size_mb: 9, modified_unix: 40, game: { name: 'League' } }),
            ];
            foldersCache = [{ name: 'Mix', pinned: false, favorite: false, created_unix: 1 }];
            gallerySort = 'big'; galleryGroup = 'game';
            const view = localGalleryItems(localFolders(), null);
            galleryGroups(sortGalleryClips([...view.clips, ...view.cards]))
                .map((g) => g.label + ':' + g.clips.map((c) => c.path || c.name).join()).join(' ')
            "#
        ),
        "League:c Multiple games:Mix"
    );
}

#[test]
fn dropping_clips_changes_the_folder_order() {
    let mut ctx = context();
    let mut order = |call: &str| eval(&mut ctx, &format!("FolderCore.{call}.join('')"));
    let paths = "['a','b','c','d']";
    assert_eq!(order(&format!("reorder({paths}, ['a'], 'c', true)")), "bcad");
    assert_eq!(order(&format!("reorder({paths}, ['d'], 'a', false)")), "dabc");
    assert_eq!(order(&format!("reorder({paths}, ['d','a'], 'c', false)")), "badc");
    assert_eq!(order(&format!("reorder({paths}, ['a','b'], 'b', true)")), "abcd");
    assert_eq!(order(&format!("reorder({paths}, ['a'], 'gone', true)")), "abcd");
    assert_eq!(order(&format!("step({paths}, 'b', 1)")), "acbd");
    assert_eq!(order(&format!("step({paths}, 'a', -1)")), "abcd");
}

#[test]
fn folder_names_are_checked_before_they_are_saved() {
    let mut ctx = context();
    let mut problem = |name: &str, current: &str| {
        eval(&mut ctx, &format!("FolderCore.nameProblem({name}, localFolders(), {current})"))
    };
    assert_eq!(problem("'New'", "''"), "");
    assert_eq!(problem("'  '", "''"), "Enter a folder name.");
    assert!(problem("'ACES'", "''").contains("“Aces”"));
    assert_eq!(problem("'ACES'", "'Aces'"), "", "changing only the case is fine");
    assert!(problem("'x'.repeat(81)", "''").contains("80"));
}

#[test]
fn an_export_skips_earlier_exports_and_is_limited() {
    let mut ctx = context();
    let state = "const f = FolderCore.find(localFolders(), 'Aces'); JSON.stringify(FolderCore.exportState(f, clipKind))";
    assert_eq!(eval(&mut ctx, state), r#"{"count":2,"problem":""}"#);
    assert!(eval(&mut ctx, "FolderCore.exportState(FolderCore.find(localFolders(), 'Empty'), clipKind).problem")
        .contains("no clips"));
    assert!(eval(
        &mut ctx,
        "FolderCore.exportState({ members: Array.from({ length: 65 }, () => clip('x', 'Y', 0)) }, clipKind).problem"
    )
    .contains("64"));
}

/// The commands and their effect on the clips already on screen.
fn with_backend(ctx: &mut Context) {
    ctx.eval(Source::from_bytes(
        r#"
        var calls = [], errors = [], currentClip = null, selectedClipPaths = new Map();
        var PlayerCore = { sameClipPath: (a, b) => a === b };
        var folderExportResults = new Map(), folderExport = null;
        plural = (count, noun) => count + ' ' + noun;
        setNotice = setDeckStatus = clearSelection = renderClips = invalidateLocalClipsRefresh = () => {};
        setError = (message) => errors.push(message);
        var fail = '';
        invoke = async (command, args) => {
            calls.push(command + ' ' + JSON.stringify(args));
            if (command === fail) throw 'the disk is full';
            if (command === 'move_to_folder') {
                return args.paths.map((path, order) => ({ path, name: args.name, order: order + 10 }));
            }
            if (command === 'rename_folder') {
                return { name: args.newName, pinned: true, favorite: true, created_unix: 5 };
            }
            if (command === 'reorder_folder') return args.orderedPaths.map((path, order) => ({ path, order }));
            return null;
        };
        var members = (name) => (FolderCore.find(localFolders(), name)?.members || []).map((c) => c.path).join(' ');
    "#,
    ))
    .unwrap();
}

#[test]
fn moving_clips_skips_the_ones_already_there_and_appends_the_rest() {
    let mut ctx = context();
    with_backend(&mut ctx);
    eval(&mut ctx, "changeFoldersOrReport(() => moveClipsToFolder(clipsCache.slice(0, 2), 'Aces'))");
    ctx.run_jobs().unwrap();
    assert_eq!(eval(&mut ctx, "calls.join('|')"), r#"move_to_folder {"name":"Aces","paths":["loose"]}"#);
    assert_eq!(eval(&mut ctx, "members('Aces')"), "one two export loose");
}

#[test]
fn a_failed_move_changes_nothing_and_says_why() {
    let mut ctx = context();
    with_backend(&mut ctx);
    eval(&mut ctx, "fail = 'move_to_folder'; changeFoldersOrReport(() => moveClipsToFolder([clipsCache[0]], 'Aces'))");
    ctx.run_jobs().unwrap();
    assert_eq!(eval(&mut ctx, "members('Aces') + '|' + errors.join()"), "one two export|the disk is full");
    // The next change isn't blocked by the failed one.
    eval(&mut ctx, "fail = ''; changeFoldersOrReport(() => moveClipsToFolder([clipsCache[0]], 'Aces'))");
    ctx.run_jobs().unwrap();
    assert_eq!(eval(&mut ctx, "members('Aces')"), "one two export loose");
}

#[test]
fn renaming_an_open_folder_keeps_it_open_with_its_clips() {
    let mut ctx = context();
    with_backend(&mut ctx);
    eval(&mut ctx, "openFolderName = 'Aces'; changeFoldersOrReport(() => renameFolder(activeFolder(), 'Best'))");
    ctx.run_jobs().unwrap();
    assert_eq!(eval(&mut ctx, "openFolderName + '|' + members('Best') + '|' + members('Aces')"), "Best|one two export|");
    assert_eq!(eval(&mut ctx, "foldersCache.map((f) => f.name).sort().join()"), "Best,Empty");
}

#[test]
fn deleting_a_folder_keeps_its_clips_unless_the_user_says_otherwise() {
    let mut ctx = context();
    with_backend(&mut ctx);
    eval(&mut ctx, "confirmFolderDelete = async () => ''; deleteFolder(FolderCore.find(localFolders(), 'Aces'))");
    ctx.run_jobs().unwrap();
    assert_eq!(eval(&mut ctx, "calls.length"), "0");
    eval(&mut ctx, "confirmFolderDelete = async () => 'keep'; deleteFolder(FolderCore.find(localFolders(), 'Aces'))");
    ctx.run_jobs().unwrap();
    assert_eq!(eval(&mut ctx, "calls.join('|')"), r#"delete_folder {"name":"Aces"}"#);
    assert_eq!(eval(&mut ctx, "listed()"), "loose two one export [Empty]");
}

#[test]
fn a_folder_stays_when_some_of_its_clips_cannot_be_recycled() {
    let mut ctx = context();
    with_backend(&mut ctx);
    eval(
        &mut ctx,
        r#"
        var completed = 0;
        completeDeletion = async () => { completed += 1; };
        confirmFolderDelete = async () => 'delete';
        const command = invoke;
        invoke = async (name, args) => name === 'delete_clips'
            ? (calls.push(name), { deleted: ['one'], undo_token: 't' }) : command(name, args);
        deleteFolder(FolderCore.find(localFolders(), 'Aces'))
        "#,
    );
    ctx.run_jobs().unwrap();
    assert_eq!(eval(&mut ctx, "calls.join('|') + '|' + completed"), "delete_clips|1");
    assert_eq!(eval(&mut ctx, "FolderCore.find(localFolders(), 'Aces').favorite"), "true");
}

#[test]
fn a_folder_deleted_with_its_clips_can_be_undone_with_them() {
    let mut ctx = context();
    with_backend(&mut ctx);
    eval(
        &mut ctx,
        r#"
        completeDeletion = async () => {};
        confirmFolderDelete = async () => 'delete';
        const command = invoke;
        invoke = async (name, args) => name === 'delete_clips'
            ? { deleted: args.paths, undo_token: 't' } : command(name, args);
        deleteFolder(FolderCore.find(localFolders(), 'Aces'))
        "#,
    );
    ctx.run_jobs().unwrap();
    assert_eq!(eval(&mut ctx, "calls.join('|')"), r#"delete_folder {"name":"Aces","undoToken":"t"}"#);
}

#[test]
fn an_export_cancelled_while_clips_are_still_saving_never_starts() {
    let mut ctx = context();
    with_backend(&mut ctx);
    eval(
        &mut ctx,
        r#"
        var saved, notices = [];
        $ = () => ({ textContent: '' });
        syncFolderChrome = () => {};
        setNotice = (text) => notices.push(text);
        flushAudioSelectionSave = () => new Promise((resolve) => { saved = resolve; });
        exportFolder(FolderCore.find(localFolders(), 'Old group'));
        "#,
    );
    ctx.run_jobs().unwrap();
    eval(&mut ctx, "cancelFolderExport(); saved()");
    ctx.run_jobs().unwrap();
    assert_eq!(eval(&mut ctx, "calls.join('|')"), "cancel_group_export undefined");
    assert_eq!(eval(&mut ctx, "notices.at(-1) + ' ' + errors.length + ' ' + folderExport"), "Export cancelled 0 null");
}

#[test]
fn an_export_shows_progress_and_can_be_cancelled() {
    let mut ctx = context();
    with_backend(&mut ctx);
    eval(
        &mut ctx,
        r#"
        var finish, notices = [], shown = { textContent: '' };
        var nodes = {};
        $ = (id) => id === 'notice' ? shown : nodes[id] ??= {
            classList: { toggle() {} }, setAttribute() {}, textContent: '', hidden: false };
        setNotice = (text) => { shown.textContent = text; notices.push(text); };
        flushAudioSelectionSave = refreshStorage = async () => {};
        fmtDur = fmtMegabytes = String;
        openFolderName = 'Aces';
        invoke = (command) => {
            calls.push(command);
            return command === 'export_group' ? new Promise((_, reject) => { finish = reject; }) : Promise.resolve();
        };
        exportFolder(activeFolder());
        "#,
    );
    ctx.run_jobs().unwrap();
    let button = "$('folder-export').textContent + ' ' + $('folder-export').disabled + ' ' + $('folder-cancel-export').hidden";
    eval(&mut ctx, "updateFolderExport({ percent: 42 })");
    assert_eq!(eval(&mut ctx, button), "Exporting 42% true false");
    assert_eq!(eval(&mut ctx, "shown.textContent"), "Exporting “Aces”… 42%");
    // Another message isn't overwritten, and a second export can't start.
    eval(&mut ctx, "shown.textContent = 'Added to favorites'; updateFolderExport({ percent: 43 }); exportFolder(activeFolder())");
    ctx.run_jobs().unwrap();
    assert_eq!(eval(&mut ctx, "shown.textContent + ' ' + calls.join()"), "Added to favorites export_group");
    eval(&mut ctx, "cancelFolderExport(); finish('folder export cancelled')");
    ctx.run_jobs().unwrap();
    assert_eq!(eval(&mut ctx, "calls.join() + ' ' + notices.at(-1) + ' ' + errors.length + ' ' + folderExport"),
        "export_group,cancel_group_export Export cancelled 0 null");
}
