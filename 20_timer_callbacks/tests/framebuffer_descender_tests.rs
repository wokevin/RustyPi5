// SPDX-License-Identifier: MIT OR Apache-2.0

#[path = "../kernel/src/bsp/_x86/video.rs"]
mod video;

#[repr(C)]
struct FramebufferInfo {
    base: u64,
    width: u32,
    height: u32,
    pixels_per_scan_line: u32,
    bgr: bool,
    frame_buffer_size: usize,
}

#[test]
fn descenders_have_space_and_survive_line_scroll() {
    const WIDTH: usize = 72;
    const HEIGHT: usize = 40;
    let mut pixels = vec![0u32; WIDTH * HEIGHT];
    let info = FramebufferInfo {
        base: pixels.as_mut_ptr() as u64,
        width: WIDTH as u32,
        height: HEIGHT as u32,
        pixels_per_scan_line: WIDTH as u32,
        bgr: false,
        frame_buffer_size: pixels.len() * core::mem::size_of::<u32>(),
    };
    video::set_framebuffer_info_addr(&info as *const FramebufferInfo as usize);
    let mut console = video::TextConsole::new().unwrap();
    for &byte in b"agpqjy" {
        console.write_byte(byte);
    }

    for column in 0..6 {
        let lit_below_baseline = (14..18).any(|y| {
            (column * 12..column * 12 + 10).any(|x| pixels[y * WIDTH + x] != 0)
        });
        assert_eq!(lit_below_baseline, column != 0, "column {column}");
    }
    assert!(pixels[18 * WIDTH..20 * WIDTH].iter().all(|pixel| *pixel == 0));
    console.write_byte(b'\n');
    console.write_byte(b'p');
    let second_line = pixels[20 * WIDTH..40 * WIDTH].to_vec();
    assert!(second_line[14 * WIDTH..18 * WIDTH].iter().any(|pixel| *pixel != 0));
    console.write_byte(b'\n');
    assert_eq!(&pixels[..20 * WIDTH], second_line.as_slice());
    assert!(pixels[20 * WIDTH..].iter().all(|pixel| *pixel == 0));
}
