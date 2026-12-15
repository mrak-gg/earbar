//! Pictures of each model and colour, by Fast Pair id. Table from ear (web)'s control.js.

/// The picture set for a Fast Pair model id, named as in ear (web)'s res/assets.
/// The colours in the names aren't reliable: b155_black shows the white Ear (2).
pub fn picture_set(id: u32) -> Option<&'static str> {
    Some(match id {
        0xDEE8C0 => "b155_black",
        0xACC520 => "b155_white",
        0x1016DD => "b157_white",
        0x03464E => "b162_black",
        0x5E3FBC => "b162_white",
        0x8B6380 => "b162_yellow",
        0xADD2C4 => "b163_black",
        0x5F8F82 => "b163_orange",
        0x2EB1CA => "b163_white",
        0xAE35FD => "b164_black",
        0x4DFC4A => "b164_orange",
        0x26C190 => "b164_white",
        0x150A27 => "b168_black",
        0xD35E18 => "b168_orange",
        0xACCE54 => "b168_white",
        0xC19ECD => "b170_black",
        0x2D6FDA => "b170_grey",
        0xA20444 => "b171_black",
        0xFEB1C7 => "b171_white",
        0xF29566 => "b172_black",
        0x2B353E => "b172_blue",
        0xA7B220 => "b172_orange",
        0xCA36A6 => "b172_white",
        0x7D46E5 | 0x056133 => "b173_black",
        0xC1EBFD | 0x77FDD8 => "b173_white",
        0xCC3444 => "b174_blue",
        0xFC3AAF => "b174_white",
        0x1EFB39 => "b175_black",
        0x563DA5 => "b175_green",
        0x73C9EB => "b175_white",
        0x19EF24 | 0x3B1320 => "b179_black",
        0xFF2AB0 | 0x359A7D => "b179_green",
        0xD9AB5D | 0x00FDED => "b179_orange",
        0x624011 => "b181_black",
        0x31D53D => "b181_white",
        0xC34F3B => "b183_black",
        0x404D6D => "b183_white",
        0x839E9A => "b183_yellow",
        0x5C587F => "b184_blue",
        0x4AEB6E => "b184_white",
        0x70F8E3 => "b185_black",
        0x509CAE => "b185_orange",
        0xED5412 => "b185_white",
        0xBFD53B => "b186_black",
        0x98D02B => "b186_pink",
        0xDE8953 => "b186_white",
        0x2F45F5 | 0xF51D3D => "b187_black",
        0x0F1A4F | 0x1D07D4 => "b187_blue",
        0x53BFE6 => "b187_green",
        0x1253C0 | 0x9EAC04 => "b187_orange",
        0x072714 => "b187_pink",
        0xE1BE45 | 0xA544CE => "b187_white",
        0xDA1280 => "b189_black",
        0x8F28ED => "b189_blue",
        0xE6673A => "b189_orange",
        0xDCD2CB => "b189_white",
        0xE9C3BE => "b190_black",
        0x148887 => "b190_pink",
        0x7B2328 => "b190_white",
        0xDB45D3 => "b190_yellow",
        0xCDFDEC => "b192_black",
        0x086485 => "b192_silver",
        0x6F6C71 => "b198_black",
        0xA292C6 => "b198_pink",
        0x810478 => "b198_white",
        0x97EF75 | 0x79B3A9 => "b198_yellow",
        _ => return None,
    })
}

/// (name on the card, name in ear (web)) for every picture in a set.
pub fn pictures(set: &str) -> &'static [(&'static str, &'static str)] {
    // headphones and the neckband are one piece
    if ["b164", "b170", "b175", "b186", "b192", "b198"].iter().any(|m| set.starts_with(m)) {
        &[("single", "duo")]
    } else {
        &[("left", "left"), ("right", "right"), ("case", "case")]
    }
}
