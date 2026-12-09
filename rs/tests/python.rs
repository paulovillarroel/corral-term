//! What the Python console measures about an agent's request, checked without herdr:
//! py/corral_py.py loaded by python3 on its own (it needs only the standard library),
//! each case in a process of its own, since numpy can't be unloaded once imported.
//! numpy's cases run where python3 has numpy, and say so where it doesn't.

use std::path::Path;
use std::process::Command;

/// Whether rng_drew() finds a draw in `request`, run after `setup` in one namespace; None
/// without python3.
fn drew(setup: &str, request: &str) -> Option<bool> {
    let py = Path::new(env!("CARGO_MANIFEST_DIR")).join("../py");
    let script = "import sys\nsys.path.insert(0, sys.argv[1])\nimport corral_py as c\nns = {}\nexec(sys.argv[2], ns)\n\
                  before = c.rng_state()\nexec(sys.argv[3], ns)\nprint(c.rng_drew(before, c.rng_state()))";
    let out = Command::new("python3").args(["-I", "-c", script]).arg(&py).args([setup, request]).output().ok()?;
    assert!(out.status.success(), "{request}: {}", String::from_utf8_lossy(&out.stderr));
    match String::from_utf8_lossy(&out.stdout).trim() {
        "True" => Some(true),
        "False" => Some(false),
        other => panic!("{request}: {other}"),
    }
}

fn has_numpy() -> bool {
    Command::new("python3").args(["-I", "-c", "import numpy"]).output().is_ok_and(|o| o.status.success())
}

/// A draw from Python's or numpy's global generator is one; importing numpy (pandas does)
/// isn't, and a draw right after the import still is, the one that brings the position
/// back where it started too. A draw that takes only numpy's cached Gaussian is one.
#[test]
fn a_draw_is_told_from_an_import() {
    let Some(moved) = drew("", "import random\nrandom.random()") else {
        eprintln!("no python3: skipped");
        return;
    };
    assert!(moved);
    assert_eq!(drew("", "x = 1"), Some(false));
    if !has_numpy() {
        eprintln!("python3 has no numpy: numpy's cases skipped");
        return;
    }
    assert_eq!(drew("", "import numpy as np"), Some(false), "an import is no draw");
    assert_eq!(drew("", "import numpy as np\nx = np.random.normal(size=10)"), Some(true));
    // 312 doubles are 624 words: the position is back where a new generator starts.
    assert_eq!(drew("", "import numpy as np\nx = np.random.random(312)"), Some(true));
    assert_eq!(drew("import numpy as np", "x = 1"), Some(false));
    assert_eq!(drew("import numpy as np", "x = np.random.randint(10)"), Some(true));
    // The first standard_normal() keeps a second Gaussian; the next one takes only that.
    assert_eq!(drew("import numpy as np\nnp.random.standard_normal()", "x = np.random.standard_normal()"), Some(true));
}
