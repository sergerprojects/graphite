from pathlib import Path
import sys, shutil
root = Path(sys.argv[1]).resolve()
assert not (root/'.git').exists(), "use disposable copy"
src=root/'frontend/src-tauri/src'
def replace(path, old, new):
    p=src/path
    s=p.read_text(encoding="utf-8")
    assert s.count(old)==1, (p,old)
    p.write_text(s.replace(old,new),encoding="utf-8")
replace('lib.rs','pub fn run() {','mod probe;\npub fn run() { probe::run() }\n#[allow(dead_code)]\nfn unused_production_run() {')
replace('audio/recording_commands.rs','static IS_RECORDING: AtomicBool', 'pub(crate) static IS_RECORDING: AtomicBool')
replace('audio/recording_commands.rs','static IS_RECORDING_STOPPING: AtomicBool', 'pub(crate) static IS_RECORDING_STOPPING: AtomicBool')
replace('quit_update.rs','    update.timeout = Some(','''    probe_stage(update,rid).await
}

pub(crate) async fn probe_stage(mut update: Update, rid: u32) -> Result<(),String> {
    update.timeout = Some(''')
replace('quit_update.rs','            api.prevent_exit();\n            drop(gate);','''            api.prevent_exit();
            assert!(gate.ready.is_some() && !gate.installing);
            crate::probe::BLOCKS.fetch_add(1,std::sync::atomic::Ordering::SeqCst);
            drop(gate);''')
replace('quit_update.rs','        finish_install(install_on_quit(package), &GATE);','''        crate::probe::mark("install-requested");
        let result=install_on_quit(package);
        match &result {
            Ok(())=>crate::probe::mark("installer-returned-ok"),
            Err(e)=>crate::probe::mark(&format!("installer-error {e}")),
        }
        finish_install(result,&GATE);''')
shutil.copyfile(Path(__file__).parent/'probe.rs',src/'probe.rs')
