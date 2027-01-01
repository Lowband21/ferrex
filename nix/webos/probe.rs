//! Tiny startup and ABI check. No window, server or credentials needed.
use std::hint::black_box;

// The cross check also inspects this function. An identical result from an
// EABI software helper would hide the loss of hardware floating point.
#[unsafe(no_mangle)]
#[inline(never)]
pub extern "C" fn ferrex_webos_float(x: f32, y: f32) -> f32 {
    (x * y + 1.0) / y
}

fn main() {
    assert!(cfg!(all(target_arch = "arm", target_pointer_width = "32")));
    let value = ferrex_webos_float(black_box(3.0), black_box(2.0));
    assert_eq!(value, 3.5);
    let answer =
        std::thread::spawn(|| std::time::Instant::now().elapsed()).join();
    assert!(answer.is_ok());
    println!("Ferrex webOS ARM EABI startup passed");
}
