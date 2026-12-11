// SPDX-License-Identifier: MIT OR Apache-2.0

#[path = "../kernel/src/device_tree.rs"]
mod device_tree;

use device_tree::{DeviceTree, Error, Event};

fn word(bytes: &mut Vec<u8>, value: u32) { bytes.extend_from_slice(&value.to_be_bytes()); }
fn node(bytes: &mut Vec<u8>, name: &[u8]) {
    word(bytes, 1); bytes.extend_from_slice(name); bytes.push(0);
    while bytes.len() % 4 != 0 { bytes.push(0); }
}
fn property(bytes: &mut Vec<u8>, name_offset: u32, value: &[u8]) {
    word(bytes, 3); word(bytes, value.len() as u32); word(bytes, name_offset);
    bytes.extend_from_slice(value);
    while bytes.len() % 4 != 0 { bytes.push(0); }
}
fn blob(structure: &[u8], strings: &[u8]) -> Vec<u8> {
    let mut bytes = vec![0; 56];
    let total = 56 + structure.len() + strings.len();
    for (offset, value) in [(0, 0xd00dfeed), (4, total as u32), (8, 56),
                            (12, (56 + structure.len()) as u32), (16, 40),
                            (20, 17), (24, 16), (32, strings.len() as u32),
                            (36, structure.len() as u32)] {
        bytes[offset..offset + 4].copy_from_slice(&value.to_be_bytes());
    }
    bytes.extend_from_slice(structure); bytes.extend_from_slice(strings); bytes
}
fn example() -> Vec<u8> {
    let mut data = Vec::new();
    node(&mut data, b""); property(&mut data, 0, b"raspberrypi,5-model-b\0");
    node(&mut data, b"pcie@1000120000"); property(&mut data, 11, &[0, 0, 0, 1]);
    word(&mut data, 2); word(&mut data, 2); word(&mut data, 9);
    blob(&data, b"compatible\0reg\0")
}
fn is_error(data: &[u8], expected: Error) {
    assert!(matches!(DeviceTree::parse(data), Err(ref actual) if *actual == expected));
}

#[test]
fn finds_pi5_firmware_64_bit_dma_window() {
    let mut stream = Vec::new();
    node(&mut stream, b"");
    property(&mut stream, 0, b"raspberrypi,5-model-b\0");
    node(&mut stream, b"pcie@1000120000");
    property(&mut stream, 0, b"brcm,bcm2712-pcie\0");
    let mut reg = Vec::new();
    for cell in [0x10, 0x0012_0000, 0, 0x9310] { word(&mut reg, cell); }
    property(&mut stream, 11, &reg);
    let mut ranges = Vec::new();
    for cell in [
        0x0200_0000, 0, 0, 0x1f, 0, 0, 0x0040_0000,
        0x4300_0000, 0x10, 0, 0, 0, 0x10, 0,
        0x0300_0000, 0xff, 0xffff_f000, 0x10, 0x0013_0000, 0, 0x1000,
    ] {
        word(&mut ranges, cell);
    }
    property(&mut stream, 15, &ranges);
    word(&mut stream, 2); word(&mut stream, 2); word(&mut stream, 9);
    let data = blob(&stream, b"compatible\0reg\0dma-ranges\0");
    let tree = DeviceTree::parse(&data).unwrap();

    assert!(tree.is_pi5_model_b().unwrap());
    let window = tree.pcie1_dma_window().unwrap().unwrap();
    assert_eq!(window.bus_start, 0x10_0000_0000);
    assert_eq!(window.physical_start, 0);
    assert_eq!(window.size, 0x10_0000_0000);
    assert_eq!(window.translate(0x0010_0000, 4096), Some(0x10_0010_0000));
    assert_eq!(window.translate(0x10_0000_0000, 1), None);
}

#[test]
fn walks_nodes_properties_and_repeats() {
    let data = example(); let tree = DeviceTree::parse(&data).unwrap();
    for _ in 0..2 {
        let mut events = tree.events();
        assert_eq!(events.next(), Ok(Some(Event::BeginNode(b""))));
        assert_eq!(events.next(), Ok(Some(Event::Property { name: b"compatible", value: b"raspberrypi,5-model-b\0" })));
        assert_eq!(events.next(), Ok(Some(Event::BeginNode(b"pcie@1000120000"))));
        assert_eq!(events.next(), Ok(Some(Event::Property { name: b"reg", value: &[0, 0, 0, 1] })));
        assert_eq!(events.next(), Ok(Some(Event::EndNode)));
        assert_eq!(events.next(), Ok(Some(Event::EndNode)));
        assert_eq!(events.next(), Ok(None)); assert_eq!(events.next(), Ok(None));
    }
}

#[test]
fn checks_pi5_compatibility_only_at_root_and_rejects_bad_properties() {
    assert!(DeviceTree::parse(&example()).unwrap().is_pi5_model_b().unwrap());
    for (root, child, expected) in [
        (b"other,board\0".as_slice(), b"raspberrypi,5-model-b\0".as_slice(), Ok(false)),
        (b"raspberrypi,5-model-b\0brcm,bcm2712\0".as_slice(), b"other,child\0".as_slice(), Ok(true)),
        (b"raspberrypi,5-model-b".as_slice(), b"other,child\0".as_slice(), Err(Error::InvalidProperty)),
        (b"raspberrypi,5-model-b\0\0".as_slice(), b"other,child\0".as_slice(), Err(Error::InvalidProperty)),
    ] {
        let mut stream = Vec::new(); node(&mut stream, b""); property(&mut stream, 0, root);
        node(&mut stream, b"child"); property(&mut stream, 0, child);
        word(&mut stream, 2); word(&mut stream, 2); word(&mut stream, 9);
        let data = blob(&stream, b"compatible\0");
        assert_eq!(DeviceTree::parse(&data).unwrap().is_pi5_model_b(), expected);
    }
    let mut stream = Vec::new(); node(&mut stream, b"");
    property(&mut stream, 0, b"other\0"); property(&mut stream, 0, b"raspberrypi,5-model-b\0");
    word(&mut stream, 2); word(&mut stream, 9);
    let data = blob(&stream, b"compatible\0");
    assert_eq!(DeviceTree::parse(&data).unwrap().is_pi5_model_b(), Err(Error::InvalidProperty));
}

#[test]
fn selects_only_an_unambiguous_enabled_pi5_psci_smc_interface() {
    for (board, method, status, duplicates, expected) in [
        (b"raspberrypi,5-model-b\0".as_slice(), b"smc\0".as_slice(), b"okay\0".as_slice(), false, true),
        (b"other,board\0".as_slice(), b"smc\0".as_slice(), b"okay\0".as_slice(), false, false),
        (b"raspberrypi,5-model-b\0".as_slice(), b"hvc\0".as_slice(), b"okay\0".as_slice(), false, false),
        (b"raspberrypi,5-model-b\0".as_slice(), b"smc\0".as_slice(), b"disabled\0".as_slice(), false, false),
        (b"raspberrypi,5-model-b\0".as_slice(), b"smc\0".as_slice(), b"okay\0".as_slice(), true, false),
    ] {
        let mut stream = Vec::new();
        node(&mut stream, b""); property(&mut stream, 0, board);
        for _ in 0..if duplicates { 2 } else { 1 } {
            node(&mut stream, b"psci");
            property(&mut stream, 0, b"arm,psci-1.0\0arm,psci-0.2\0");
            property(&mut stream, 11, method); property(&mut stream, 18, status);
            word(&mut stream, 2);
        }
        word(&mut stream, 2); word(&mut stream, 9);
        let data = blob(&stream, b"compatible\0method\0status\0");
        assert_eq!(DeviceTree::parse(&data).unwrap().has_pi5_psci_smc(), Ok(expected));
    }
}

#[test]
fn rejects_all_truncated_prefixes() {
    let data = example();
    for end in 0..data.len() { assert!(DeviceTree::parse(&data[..end]).is_err(), "prefix {end}"); }
}

#[test]
fn rejects_bad_header_layout_and_reservations() {
    let data = example();
    for (at, value, error) in [(0, 0u32, Error::InvalidMagic), (4, 2_097_153, Error::InvalidBounds),
        (20, 16, Error::UnsupportedVersion), (24, 18, Error::UnsupportedVersion),
        (16, 41, Error::InvalidLayout), (8, 55, Error::InvalidLayout),
        (12, 56, Error::InvalidLayout)] {
        let mut bad = data.clone(); bad[at..at + 4].copy_from_slice(&value.to_be_bytes());
        is_error(&bad, error);
    }
    let mut bad = data.clone(); bad[40] = 1;
    is_error(&bad, Error::InvalidLayout);
}

#[test]
fn single_byte_mutations_never_panic() {
    let original = example();
    for index in 0..original.len() {
        for value in 0u8..=255 {
            let mut data = original.clone(); data[index] = value;
            if let Ok(tree) = DeviceTree::parse(&data) {
                let mut events = tree.events();
                while events.next().unwrap().is_some() {}
                let _ = tree.find_compatible(b"raspberrypi,5-model-b", 0);
            }
        }
    }
}

#[test]
fn rejects_bad_tokens_order_and_names() {
    let mut stream = Vec::new(); node(&mut stream, b""); node(&mut stream, b"child");
    word(&mut stream, 2); property(&mut stream, 0, b"x"); word(&mut stream, 2); word(&mut stream, 9);
    is_error(&blob(&stream, b"p\0"), Error::InvalidStructure);
    let mut stream = Vec::new(); node(&mut stream, b""); property(&mut stream, 1, b"");
    word(&mut stream, 2); word(&mut stream, 9);
    is_error(&blob(&stream, b"x"), Error::InvalidStructure);
    let mut stream = Vec::new(); node(&mut stream, b""); property(&mut stream, 0, b"x");
    stream[21] = 1; word(&mut stream, 2); word(&mut stream, 9);
    assert!(DeviceTree::parse(&blob(&stream, b"p\0")).is_ok());
    let mut stream = Vec::new(); node(&mut stream, b""); word(&mut stream, 2); word(&mut stream, 9); word(&mut stream, 4);
    is_error(&blob(&stream, b""), Error::InvalidStructure);
}

#[test]
fn bounds_tree_depth() {
    let mut stream = Vec::new(); node(&mut stream, b"");
    for _ in 0..63 { node(&mut stream, b"n"); }
    for _ in 0..64 { word(&mut stream, 2); } word(&mut stream, 9);
    let data = blob(&stream, b"");
    let tree = DeviceTree::parse(&data).unwrap();
    assert_eq!(tree.find_compatible(b"missing", 0).unwrap().count, 0);
    let mut stream = Vec::new(); node(&mut stream, b"");
    for _ in 0..64 { node(&mut stream, b"n"); }
    for _ in 0..65 { word(&mut stream, 2); } word(&mut stream, 9);
    is_error(&blob(&stream, b""), Error::DepthExceeded);
}

#[test]
fn discovers_compatible_nodes_and_respects_disabled_ancestors() {
    use device_tree::NodeMatch;
    let mut stream = Vec::new();
    node(&mut stream, b"");
    node(&mut stream, b"disabled-bus"); property(&mut stream, 11, b"disabled\0");
    node(&mut stream, b"hidden"); property(&mut stream, 0, b"vendor,device\0");
    property(&mut stream, 11, b"okay\0"); word(&mut stream, 2); word(&mut stream, 2);
    node(&mut stream, b"parent"); property(&mut stream, 0, b"vendor,device\0");
    node(&mut stream, b"child"); property(&mut stream, 0, b"vendor,other\0vendor,device\0");
    property(&mut stream, 11, b"ok\0"); word(&mut stream, 2); word(&mut stream, 2);
    node(&mut stream, b"reserved"); property(&mut stream, 11, b"reserved\0");
    property(&mut stream, 0, b"vendor,device\0"); word(&mut stream, 2);
    node(&mut stream, b"failed"); property(&mut stream, 11, b"fail-error\0");
    property(&mut stream, 0, b"vendor,device\0"); word(&mut stream, 2);
    word(&mut stream, 2); word(&mut stream, 9);
    let data = blob(&stream, b"compatible\0status\0");
    let tree = DeviceTree::parse(&data).unwrap();
    let child = tree.find_compatible(b"vendor,device", 0).unwrap();
    assert_eq!(child.count, 2);
    assert_eq!(child.selected, Some(NodeMatch { name: b"child", ordinal: 4 }));
    let parent = tree.find_compatible(b"vendor,device", 1).unwrap();
    assert_eq!(parent.selected, Some(NodeMatch { name: b"parent", ordinal: 3 }));
    assert_eq!(tree.find_compatible(b"vendor,device", 2).unwrap().selected, None);
    assert_eq!(tree.find_compatible(b"vendor", 0).unwrap().count, 0);
    assert_eq!(tree.find_compatible(b"", 0).err(), Some(Error::InvalidQuery));
    assert_eq!(tree.find_compatible(b"vendor\0device", 0).err(), Some(Error::InvalidQuery));
}

#[test]
fn discovery_rejects_malformed_and_duplicate_properties_even_after_a_match() {
    for (name, value, duplicate) in [
        (0, b"".as_slice(), false), (0, b"missing-nul", false),
        (0, b"name\0\0", false), (0, b"name\0other\0", true),
        (11, b"okay\0extra\0", false), (11, b"unknown\0", false),
        (11, b"fail-\0", false), (11, b"okay\0", true),
    ] {
        let mut stream = Vec::new(); node(&mut stream, b"");
        node(&mut stream, b"first"); property(&mut stream, 0, b"match\0"); word(&mut stream, 2);
        node(&mut stream, b"later"); property(&mut stream, name, value);
        if duplicate { property(&mut stream, name, value); }
        word(&mut stream, 2); word(&mut stream, 2); word(&mut stream, 9);
        let data = blob(&stream, b"compatible\0status\0");
        assert_eq!(DeviceTree::parse(&data).unwrap().find_compatible(b"match", 0).err(), Some(Error::InvalidProperty));
    }
}

#[test]
#[ignore]
fn parses_generated_qemu_virt_tree() {
    let path = std::env::var_os("RUSTYPI5_TEST_DTB").expect("set RUSTYPI5_TEST_DTB to a QEMU-generated device tree");
    let bytes = std::fs::read(path).unwrap();
    let tree = DeviceTree::parse(&bytes).unwrap();
    let mut events = tree.events(); let mut nodes = 0; let mut properties = 0;
    while let Some(event) = events.next().unwrap() {
        match event { Event::BeginNode(_) => nodes += 1, Event::Property { .. } => properties += 1, _ => {} }
    }
    assert!(nodes > 1 && properties > 1);
    assert!(tree.find_compatible(b"arm,pl011", 0).unwrap().count > 0);
}
