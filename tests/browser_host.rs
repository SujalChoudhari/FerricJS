use std::{path::Path, rc::Rc};

use ferricjs::{Context, evaluate_script, host::{HostEventLoop, HostModuleLoader}};

#[path = "../examples/browser_embed.rs"]
mod example;

#[test]
fn browser_style_host_runs_scripts_without_standalone_or_native_imports() {
    example::main().unwrap();
}

#[test]
fn browser_event_loop_runs_headless_game_of_life_via_timers() {
    let loader = Rc::new(HostModuleLoader::default());
    let mut context = Context::builder().module_loader(loader).build().unwrap();
    let event_loop = HostEventLoop::new();
    event_loop.install(&mut context).unwrap();

    let script = r#"
        let finalAlive = -1;
        let microtaskRan = false;
        let cancelledRan = false;
        const rows = 16, cols = 16, gens = 10;
        let grid = new Array(rows * cols).fill(0);
        // Glider
        grid[1 * cols + 2] = 1;
        grid[2 * cols + 3] = 1;
        grid[3 * cols + 1] = 1;
        grid[3 * cols + 2] = 1;
        grid[3 * cols + 3] = 1;

        const cancelledId = setTimeout(() => { cancelledRan = true; }, 0);
        clearTimeout(cancelledId);
        queueMicrotask(() => { microtaskRan = true; });

        const t0 = performance.now();
        let g = 0;
        function tick() {
            if (g >= gens) {
                let alive = 0;
                for (let i = 0; i < grid.length; i++) alive += grid[i];
                finalAlive = alive;
                return;
            }
            const next = new Array(rows * cols).fill(0);
            for (let r = 0; r < rows; r++) {
                for (let c = 0; c < cols; c++) {
                    let nb = 0;
                    for (let dr = -1; dr <= 1; dr++) {
                        for (let dc = -1; dc <= 1; dc++) {
                            if (dr === 0 && dc === 0) continue;
                            const nr = r + dr, nc = c + dc;
                            if (nr >= 0 && nr < rows && nc >= 0 && nc < cols) {
                                nb += grid[nr * cols + nc];
                            }
                        }
                    }
                    const cur = grid[r * cols + c];
                    next[r * cols + c] = (nb === 3 || (cur === 1 && nb === 2)) ? 1 : 0;
                }
            }
            grid = next;
            g++;
            setTimeout(tick, 0);
        }
        setTimeout(tick, 0);
    "#;

    evaluate_script(&mut context, script, Path::new("/life-worker.js")).unwrap();
    event_loop.run_until_idle(&mut context).unwrap();

    let alive = evaluate_script(&mut context, "finalAlive", Path::new("/life-worker.js"))
        .unwrap()
        .as_number();
    let micro = evaluate_script(&mut context, "microtaskRan", Path::new("/life-worker.js"))
        .unwrap()
        .as_boolean();
    let cancelled = evaluate_script(&mut context, "cancelledRan", Path::new("/life-worker.js"))
        .unwrap()
        .as_boolean();
    let elapsed = evaluate_script(&mut context, "performance.now() - t0", Path::new("/life-worker.js"))
        .unwrap()
        .as_number();

    assert_eq!(alive, Some(5.0)); // glider preserves 5 live cells
    assert_eq!(micro, Some(true));
    assert_eq!(cancelled, Some(false));
    assert!(elapsed.unwrap_or(-1.0) >= 0.0);
    assert_eq!(event_loop.pending_timers(), 0);
}
