use nova_abi::{package::Package, user::TEXT_BASE};

pub fn elf() -> Vec<u8> {
    let mut bytes = vec![0; 4097];
    bytes[..7].copy_from_slice(b"\x7fELF\x02\x01\x01");
    bytes[16..18].copy_from_slice(&2_u16.to_le_bytes());
    bytes[18..20].copy_from_slice(&62_u16.to_le_bytes());
    bytes[20..24].copy_from_slice(&1_u32.to_le_bytes());
    bytes[24..32].copy_from_slice(&TEXT_BASE.to_le_bytes());
    bytes[32..40].copy_from_slice(&64_u64.to_le_bytes());
    bytes[52..54].copy_from_slice(&64_u16.to_le_bytes());
    bytes[54..56].copy_from_slice(&56_u16.to_le_bytes());
    bytes[56..58].copy_from_slice(&1_u16.to_le_bytes());
    bytes[64..68].copy_from_slice(&1_u32.to_le_bytes());
    bytes[68..72].copy_from_slice(&5_u32.to_le_bytes());
    bytes[72..80].copy_from_slice(&4096_u64.to_le_bytes());
    bytes[80..88].copy_from_slice(&TEXT_BASE.to_le_bytes());
    bytes[96..104].copy_from_slice(&1_u64.to_le_bytes());
    bytes[104..112].copy_from_slice(&1_u64.to_le_bytes());
    bytes[112..120].copy_from_slice(&4096_u64.to_le_bytes());
    bytes[4096] = 0xc3;
    bytes
}

pub fn encode(package: &Package<'_>) -> Vec<u8> {
    let mut bytes = package.header().to_vec();
    bytes.extend_from_slice(package.name().as_bytes());
    for dependency in package.dependencies().iter() {
        bytes.extend_from_slice(&dependency.encode());
    }
    bytes.extend_from_slice(package.executable());
    bytes
}
