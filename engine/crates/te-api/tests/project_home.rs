//! Where the search for `tern.toml` stops. In a file of its own: it changes the home folder of the
//! whole process.

mod common;

use common::Folder;
use te_api::project::Project;

#[test]
fn a_project_file_in_the_home_folder_does_not_take_what_is_below() {
    let base = Folder::new("home");
    let home = base.path().join("me");
    base.write("tern.toml", "");
    base.write("me/tern.toml", "");
    base.write("me/downloads/game/main.tern", "");
    base.write("me/here.tern", "");
    base.write("me/work/tern.toml", "");
    base.write("me/work/src/main.tern", "");
    // SAFETY: the only test of this program, so no other thread reads the environment.
    unsafe {
        std::env::set_var("HOME", &home);
        std::env::set_var("USERPROFILE", &home);
    }
    let root = |script: &str| Project::of_script(home.join(script)).unwrap().root;
    assert_eq!(
        root("downloads/game/main.tern"),
        home.join("downloads/game")
    );
    // Next to it, it is the script's own.
    assert_eq!(root("here.tern"), home);
    // Projects below the home folder are found as ever.
    assert_eq!(root("work/src/main.tern"), home.join("work"));
}
