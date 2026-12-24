mod gateway;
mod injector;
mod overlay;
mod protocol;

use gateway::AgentGateway;
use protocol::{GatewayCommand, GatewayReply, DEFAULT_LISTEN_ADDR};
use std::time::{Duration, Instant};

struct CliArgs {
    listen: String,
    max_pointers: u32,
    overlay: bool,
}

fn parse_args() -> CliArgs {
    let mut listen = DEFAULT_LISTEN_ADDR.to_string();
    let mut max_pointers: u32 = 16;
    let mut overlay = true;
    let args: Vec<String> = std::env::args().skip(1).collect();
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--listen" if i + 1 < args.len() => {
                listen = args[i + 1].clone();
                i += 2;
            }
            "--max-pointers" if i + 1 < args.len() => {
                if let Ok(v) = args[i + 1].parse::<u32>() {
                    max_pointers = v.clamp(1, 256);
                }
                i += 2;
            }
            "--no-overlay" => {
                overlay = false;
                i += 1;
            }
            "--help" | "-h" => {
                println!(
                    "duopointer-windows {}\n\nUsage:\n  duopointer-windows [--listen 127.0.0.1:17420] [--max-pointers 16] [--no-overlay]",
                    env!("CARGO_PKG_VERSION")
                );
                std::process::exit(0);
            }
            _ => {
                i += 1;
            }
        }
    }
    CliArgs {
        listen,
        max_pointers,
        overlay,
    }
}

#[cfg(windows)]
fn run(cli: CliArgs) -> Result<(), String> {
    let mut engine = injector::WindowsPointerEngine::new(cli.max_pointers)?;
    let mut hud = if cli.overlay {
        match overlay::MultiCursorOverlay::new(
            engine.virtual_x,
            engine.virtual_y,
            engine.virtual_w,
            engine.virtual_h,
        ) {
            Ok(h) => Some(h),
            Err(e) => {
                eprintln!("[duopointer-windows] HUD disabled ({})", e);
                None
            }
        }
    } else {
        None
    };

    let gw = AgentGateway::start(&cli.listen)
        .map_err(|e| format!("failed to bind gateway on {}: {}", cli.listen, e))?;

    eprintln!(
        "[duopointer-windows] ready (virtual desktop {}x{} at ({}, {}), max {} synthetic PT_TOUCH pointers, human mouse untouched)",
        engine.virtual_w, engine.virtual_h, engine.virtual_x, engine.virtual_y, cli.max_pointers
    );
    if cli.max_pointers >= 3 && injector::win11_multifinger_gestures_enabled() {
        eprintln!(
            "[duopointer-windows] note: Windows 11 3- and 4-finger touch gestures appear enabled (HKCU\\Control Panel\\Desktop\\TouchGestureSetting != 0)."
        );
        eprintln!(
            "[duopointer-windows]       1-2 simultaneous AI pointers + human mouse work out-of-the-box; for 3+ simultaneous pointers, disable Settings -> Bluetooth & devices -> Touch -> 'Three- and four-finger touch gestures'."
        );
    }
    eprintln!(
        "[duopointer-windows] connect MCP via: python mcp/duopointer_mcp.py --socket tcp://{}",
        gw.bound_addr
    );

    let mut dirty = false;
    let mut last_render = Instant::now();
    let frame_budget = Duration::from_millis(16);

    loop {
        if let Some(ref h) = hud {
            h.pump_messages();
        }

        let mut processed = 0usize;
        while let Ok(req) = gw.rx.try_recv() {
            processed += 1;
            let reply = match req.cmd {
                GatewayCommand::CreateAgent { id, name, color, x, y } => {
                    match engine.create_agent(id, name, color, x, y) {
                        Ok(()) => {
                            dirty = true;
                            GatewayReply::ok("accepted")
                        }
                        Err(e) => GatewayReply::err(e),
                    }
                }
                GatewayCommand::RemoveAgent { id } => match engine.remove_agent(id) {
                    Ok(()) => {
                        dirty = true;
                        GatewayReply::ok("accepted")
                    }
                    Err(e) => GatewayReply::err(e),
                },
                GatewayCommand::Move { id, x, y } => {
                    if let Some(ref mut h) = hud {
                        if engine.has_active_contacts() {
                            h.before_touch_inject(&engine.active_contact_points());
                        }
                    }
                    match engine.move_agent(id, x, y) {
                        Ok(()) => {
                            dirty = true;
                            GatewayReply::ok("accepted")
                        }
                        Err(e) => GatewayReply::err(e),
                    }
                }
                GatewayCommand::Button { id, button, pressed } => {
                    if button.eq_ignore_ascii_case("left") {
                        if let Some(ref mut h) = hud {
                            let mut pts = engine.active_contact_points();
                            if let Some(a) = engine.agents.get(&id) {
                                pts.push((a.x.round() as i32, a.y.round() as i32));
                            }
                            h.before_touch_inject(&pts);
                        }
                    }
                    match engine.set_button(id, &button, pressed) {
                        Ok(()) => {
                            if button.eq_ignore_ascii_case("left") {
                                if let Some(ref mut h) = hud {
                                    let pts = engine.active_contact_points();
                                    h.sync_human_cursor(!pts.is_empty(), &pts);
                                }
                            }
                            dirty = true;
                            GatewayReply::ok("accepted")
                        }
                        Err(e) => GatewayReply::err(e),
                    }
                }
                GatewayCommand::Scroll { id, dx, dy } => match engine.scroll_agent(id, dx, dy) {
                    Ok(()) => GatewayReply::ok("accepted"),
                    Err(e) => GatewayReply::err(e),
                },
                GatewayCommand::Key { id, keycode, pressed } => {
                    match engine.send_key(id, keycode, pressed) {
                        Ok(()) => GatewayReply::ok("accepted"),
                        Err(e) => GatewayReply::err(e),
                    }
                }
                GatewayCommand::Screenshot { path } => match engine.capture_ppm(&path) {
                    Ok(()) => GatewayReply::ok(format!("saved {}", path)),
                    Err(e) => GatewayReply::err(e),
                },
                GatewayCommand::Record { .. } => {
                    GatewayReply::ok("recording is managed externally on Windows (e.g. OBS / WGC)")
                }
                GatewayCommand::ListState => GatewayReply {
                    ok: true,
                    message: format!("{} active agents", engine.agents.len()),
                    agents: Some(engine.snapshots()),
                },
            };
            let _ = req.reply_tx.send(reply);
            if processed >= 64 {
                break;
            }
        }

        if let Some(ref mut h) = hud {
            let pts = engine.active_contact_points();
            h.sync_human_cursor(!pts.is_empty(), &pts);
        }

        if dirty && last_render.elapsed() >= frame_budget {
            if let Some(ref mut h) = hud {
                h.render(&engine.agents);
            }
            dirty = false;
            last_render = Instant::now();
        }

        if processed == 0 {
            std::thread::sleep(Duration::from_millis(2));
        }
    }
}

#[cfg(not(windows))]
fn run(_cli: CliArgs) -> Result<(), String> {
    Err("duopointer-windows only runs on Windows 10/11; on Linux use compositor/".to_string())
}

fn main() {
    let cli = parse_args();
    if let Err(err) = run(cli) {
        eprintln!("[duopointer-windows] error: {}", err);
        std::process::exit(1);
    }
}
