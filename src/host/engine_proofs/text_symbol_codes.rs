//! The built-in encodings of Symbol and ZapfDingbats, every code of both: the
//! character it reads as and how far it advances, in a file that names the font
//! and states neither an encoding nor widths.
//!
//! The rows are Adobe's: the code, the glyph's name and its advance from the
//! `C`, `N` and `WX` of the Core 14 AFM files, and the character of that name in
//! the Adobe Glyph List (`glyphlist.txt`, and `zapfdingbats.txt` for the
//! `a` names). Three glyphs of Symbol have two characters in Unicode's file of
//! Adobe's encoding (`MAPPINGS/VENDORS/ADOBE/symbol.txt`), a Greek letter and a
//! sign: Delta, Omega and mu read as the letters.
//!
//! Poppler reads this page the same but for two things: it gives the signs for
//! those three, and nothing for the Euro at A0, which its table does not have.

use super::redact_save::{obj, stream, write_pdf};
use crate::PdfDocument;

#[rustfmt::skip]
const SYMBOL: [(u8, &str, u32, u16); 189] = [
    (0x20, "space", 0x0020, 250), (0x21, "exclam", 0x0021, 333), (0x22, "universal", 0x2200, 713),
    (0x23, "numbersign", 0x0023, 500), (0x24, "existential", 0x2203, 549),
    (0x25, "percent", 0x0025, 833), (0x26, "ampersand", 0x0026, 778), (0x27, "suchthat", 0x220B, 439),
    (0x28, "parenleft", 0x0028, 333), (0x29, "parenright", 0x0029, 333),
    (0x2A, "asteriskmath", 0x2217, 500), (0x2B, "plus", 0x002B, 549), (0x2C, "comma", 0x002C, 250),
    (0x2D, "minus", 0x2212, 549), (0x2E, "period", 0x002E, 250), (0x2F, "slash", 0x002F, 278),
    (0x30, "zero", 0x0030, 500), (0x31, "one", 0x0031, 500), (0x32, "two", 0x0032, 500),
    (0x33, "three", 0x0033, 500), (0x34, "four", 0x0034, 500), (0x35, "five", 0x0035, 500),
    (0x36, "six", 0x0036, 500), (0x37, "seven", 0x0037, 500), (0x38, "eight", 0x0038, 500),
    (0x39, "nine", 0x0039, 500), (0x3A, "colon", 0x003A, 278), (0x3B, "semicolon", 0x003B, 278),
    (0x3C, "less", 0x003C, 549), (0x3D, "equal", 0x003D, 549), (0x3E, "greater", 0x003E, 549),
    (0x3F, "question", 0x003F, 444), (0x40, "congruent", 0x2245, 549), (0x41, "Alpha", 0x0391, 722),
    (0x42, "Beta", 0x0392, 667), (0x43, "Chi", 0x03A7, 722), (0x44, "Delta", 0x0394, 612),
    (0x45, "Epsilon", 0x0395, 611), (0x46, "Phi", 0x03A6, 763), (0x47, "Gamma", 0x0393, 603),
    (0x48, "Eta", 0x0397, 722), (0x49, "Iota", 0x0399, 333), (0x4A, "theta1", 0x03D1, 631),
    (0x4B, "Kappa", 0x039A, 722), (0x4C, "Lambda", 0x039B, 686), (0x4D, "Mu", 0x039C, 889),
    (0x4E, "Nu", 0x039D, 722), (0x4F, "Omicron", 0x039F, 722), (0x50, "Pi", 0x03A0, 768),
    (0x51, "Theta", 0x0398, 741), (0x52, "Rho", 0x03A1, 556), (0x53, "Sigma", 0x03A3, 592),
    (0x54, "Tau", 0x03A4, 611), (0x55, "Upsilon", 0x03A5, 690), (0x56, "sigma1", 0x03C2, 439),
    (0x57, "Omega", 0x03A9, 768), (0x58, "Xi", 0x039E, 645), (0x59, "Psi", 0x03A8, 795),
    (0x5A, "Zeta", 0x0396, 611), (0x5B, "bracketleft", 0x005B, 333), (0x5C, "therefore", 0x2234, 863),
    (0x5D, "bracketright", 0x005D, 333), (0x5E, "perpendicular", 0x22A5, 658),
    (0x5F, "underscore", 0x005F, 500), (0x60, "radicalex", 0xF8E5, 500), (0x61, "alpha", 0x03B1, 631),
    (0x62, "beta", 0x03B2, 549), (0x63, "chi", 0x03C7, 549), (0x64, "delta", 0x03B4, 494),
    (0x65, "epsilon", 0x03B5, 439), (0x66, "phi", 0x03C6, 521), (0x67, "gamma", 0x03B3, 411),
    (0x68, "eta", 0x03B7, 603), (0x69, "iota", 0x03B9, 329), (0x6A, "phi1", 0x03D5, 603),
    (0x6B, "kappa", 0x03BA, 549), (0x6C, "lambda", 0x03BB, 549), (0x6D, "mu", 0x03BC, 576),
    (0x6E, "nu", 0x03BD, 521), (0x6F, "omicron", 0x03BF, 549), (0x70, "pi", 0x03C0, 549),
    (0x71, "theta", 0x03B8, 521), (0x72, "rho", 0x03C1, 549), (0x73, "sigma", 0x03C3, 603),
    (0x74, "tau", 0x03C4, 439), (0x75, "upsilon", 0x03C5, 576), (0x76, "omega1", 0x03D6, 713),
    (0x77, "omega", 0x03C9, 686), (0x78, "xi", 0x03BE, 493), (0x79, "psi", 0x03C8, 686),
    (0x7A, "zeta", 0x03B6, 494), (0x7B, "braceleft", 0x007B, 480), (0x7C, "bar", 0x007C, 200),
    (0x7D, "braceright", 0x007D, 480), (0x7E, "similar", 0x223C, 549), (0xA0, "Euro", 0x20AC, 750),
    (0xA1, "Upsilon1", 0x03D2, 620), (0xA2, "minute", 0x2032, 247), (0xA3, "lessequal", 0x2264, 549),
    (0xA4, "fraction", 0x2044, 167), (0xA5, "infinity", 0x221E, 713), (0xA6, "florin", 0x0192, 500),
    (0xA7, "club", 0x2663, 753), (0xA8, "diamond", 0x2666, 753), (0xA9, "heart", 0x2665, 753),
    (0xAA, "spade", 0x2660, 753), (0xAB, "arrowboth", 0x2194, 1042), (0xAC, "arrowleft", 0x2190, 987),
    (0xAD, "arrowup", 0x2191, 603), (0xAE, "arrowright", 0x2192, 987), (0xAF, "arrowdown", 0x2193, 603),
    (0xB0, "degree", 0x00B0, 400), (0xB1, "plusminus", 0x00B1, 549), (0xB2, "second", 0x2033, 411),
    (0xB3, "greaterequal", 0x2265, 549), (0xB4, "multiply", 0x00D7, 549),
    (0xB5, "proportional", 0x221D, 713), (0xB6, "partialdiff", 0x2202, 494),
    (0xB7, "bullet", 0x2022, 460), (0xB8, "divide", 0x00F7, 549), (0xB9, "notequal", 0x2260, 549),
    (0xBA, "equivalence", 0x2261, 549), (0xBB, "approxequal", 0x2248, 549),
    (0xBC, "ellipsis", 0x2026, 1000), (0xBD, "arrowvertex", 0xF8E6, 603),
    (0xBE, "arrowhorizex", 0xF8E7, 1000), (0xBF, "carriagereturn", 0x21B5, 658),
    (0xC0, "aleph", 0x2135, 823), (0xC1, "Ifraktur", 0x2111, 686), (0xC2, "Rfraktur", 0x211C, 795),
    (0xC3, "weierstrass", 0x2118, 987), (0xC4, "circlemultiply", 0x2297, 768),
    (0xC5, "circleplus", 0x2295, 768), (0xC6, "emptyset", 0x2205, 823),
    (0xC7, "intersection", 0x2229, 768), (0xC8, "union", 0x222A, 768),
    (0xC9, "propersuperset", 0x2283, 713), (0xCA, "reflexsuperset", 0x2287, 713),
    (0xCB, "notsubset", 0x2284, 713), (0xCC, "propersubset", 0x2282, 713),
    (0xCD, "reflexsubset", 0x2286, 713), (0xCE, "element", 0x2208, 713),
    (0xCF, "notelement", 0x2209, 713), (0xD0, "angle", 0x2220, 768), (0xD1, "gradient", 0x2207, 713),
    (0xD2, "registerserif", 0xF6DA, 790), (0xD3, "copyrightserif", 0xF6D9, 790),
    (0xD4, "trademarkserif", 0xF6DB, 890), (0xD5, "product", 0x220F, 823),
    (0xD6, "radical", 0x221A, 549), (0xD7, "dotmath", 0x22C5, 250), (0xD8, "logicalnot", 0x00AC, 713),
    (0xD9, "logicaland", 0x2227, 603), (0xDA, "logicalor", 0x2228, 603),
    (0xDB, "arrowdblboth", 0x21D4, 1042), (0xDC, "arrowdblleft", 0x21D0, 987),
    (0xDD, "arrowdblup", 0x21D1, 603), (0xDE, "arrowdblright", 0x21D2, 987),
    (0xDF, "arrowdbldown", 0x21D3, 603), (0xE0, "lozenge", 0x25CA, 494),
    (0xE1, "angleleft", 0x2329, 329), (0xE2, "registersans", 0xF8E8, 790),
    (0xE3, "copyrightsans", 0xF8E9, 790), (0xE4, "trademarksans", 0xF8EA, 786),
    (0xE5, "summation", 0x2211, 713), (0xE6, "parenlefttp", 0xF8EB, 384),
    (0xE7, "parenleftex", 0xF8EC, 384), (0xE8, "parenleftbt", 0xF8ED, 384),
    (0xE9, "bracketlefttp", 0xF8EE, 384), (0xEA, "bracketleftex", 0xF8EF, 384),
    (0xEB, "bracketleftbt", 0xF8F0, 384), (0xEC, "bracelefttp", 0xF8F1, 494),
    (0xED, "braceleftmid", 0xF8F2, 494), (0xEE, "braceleftbt", 0xF8F3, 494),
    (0xEF, "braceex", 0xF8F4, 494), (0xF1, "angleright", 0x232A, 329), (0xF2, "integral", 0x222B, 274),
    (0xF3, "integraltp", 0x2320, 686), (0xF4, "integralex", 0xF8F5, 686),
    (0xF5, "integralbt", 0x2321, 686), (0xF6, "parenrighttp", 0xF8F6, 384),
    (0xF7, "parenrightex", 0xF8F7, 384), (0xF8, "parenrightbt", 0xF8F8, 384),
    (0xF9, "bracketrighttp", 0xF8F9, 384), (0xFA, "bracketrightex", 0xF8FA, 384),
    (0xFB, "bracketrightbt", 0xF8FB, 384), (0xFC, "bracerighttp", 0xF8FC, 494),
    (0xFD, "bracerightmid", 0xF8FD, 494), (0xFE, "bracerightbt", 0xF8FE, 494),
];

#[rustfmt::skip]
const DINGBATS: [(u8, &str, u32, u16); 202] = [
    (0x20, "space", 0x0020, 278), (0x21, "a1", 0x2701, 974), (0x22, "a2", 0x2702, 961),
    (0x23, "a202", 0x2703, 974), (0x24, "a3", 0x2704, 980), (0x25, "a4", 0x260E, 719),
    (0x26, "a5", 0x2706, 789), (0x27, "a119", 0x2707, 790), (0x28, "a118", 0x2708, 791),
    (0x29, "a117", 0x2709, 690), (0x2A, "a11", 0x261B, 960), (0x2B, "a12", 0x261E, 939),
    (0x2C, "a13", 0x270C, 549), (0x2D, "a14", 0x270D, 855), (0x2E, "a15", 0x270E, 911),
    (0x2F, "a16", 0x270F, 933), (0x30, "a105", 0x2710, 911), (0x31, "a17", 0x2711, 945),
    (0x32, "a18", 0x2712, 974), (0x33, "a19", 0x2713, 755), (0x34, "a20", 0x2714, 846),
    (0x35, "a21", 0x2715, 762), (0x36, "a22", 0x2716, 761), (0x37, "a23", 0x2717, 571),
    (0x38, "a24", 0x2718, 677), (0x39, "a25", 0x2719, 763), (0x3A, "a26", 0x271A, 760),
    (0x3B, "a27", 0x271B, 759), (0x3C, "a28", 0x271C, 754), (0x3D, "a6", 0x271D, 494),
    (0x3E, "a7", 0x271E, 552), (0x3F, "a8", 0x271F, 537), (0x40, "a9", 0x2720, 577),
    (0x41, "a10", 0x2721, 692), (0x42, "a29", 0x2722, 786), (0x43, "a30", 0x2723, 788),
    (0x44, "a31", 0x2724, 788), (0x45, "a32", 0x2725, 790), (0x46, "a33", 0x2726, 793),
    (0x47, "a34", 0x2727, 794), (0x48, "a35", 0x2605, 816), (0x49, "a36", 0x2729, 823),
    (0x4A, "a37", 0x272A, 789), (0x4B, "a38", 0x272B, 841), (0x4C, "a39", 0x272C, 823),
    (0x4D, "a40", 0x272D, 833), (0x4E, "a41", 0x272E, 816), (0x4F, "a42", 0x272F, 831),
    (0x50, "a43", 0x2730, 923), (0x51, "a44", 0x2731, 744), (0x52, "a45", 0x2732, 723),
    (0x53, "a46", 0x2733, 749), (0x54, "a47", 0x2734, 790), (0x55, "a48", 0x2735, 792),
    (0x56, "a49", 0x2736, 695), (0x57, "a50", 0x2737, 776), (0x58, "a51", 0x2738, 768),
    (0x59, "a52", 0x2739, 792), (0x5A, "a53", 0x273A, 759), (0x5B, "a54", 0x273B, 707),
    (0x5C, "a55", 0x273C, 708), (0x5D, "a56", 0x273D, 682), (0x5E, "a57", 0x273E, 701),
    (0x5F, "a58", 0x273F, 826), (0x60, "a59", 0x2740, 815), (0x61, "a60", 0x2741, 789),
    (0x62, "a61", 0x2742, 789), (0x63, "a62", 0x2743, 707), (0x64, "a63", 0x2744, 687),
    (0x65, "a64", 0x2745, 696), (0x66, "a65", 0x2746, 689), (0x67, "a66", 0x2747, 786),
    (0x68, "a67", 0x2748, 787), (0x69, "a68", 0x2749, 713), (0x6A, "a69", 0x274A, 791),
    (0x6B, "a70", 0x274B, 785), (0x6C, "a71", 0x25CF, 791), (0x6D, "a72", 0x274D, 873),
    (0x6E, "a73", 0x25A0, 761), (0x6F, "a74", 0x274F, 762), (0x70, "a203", 0x2750, 762),
    (0x71, "a75", 0x2751, 759), (0x72, "a204", 0x2752, 759), (0x73, "a76", 0x25B2, 892),
    (0x74, "a77", 0x25BC, 892), (0x75, "a78", 0x25C6, 788), (0x76, "a79", 0x2756, 784),
    (0x77, "a81", 0x25D7, 438), (0x78, "a82", 0x2758, 138), (0x79, "a83", 0x2759, 277),
    (0x7A, "a84", 0x275A, 415), (0x7B, "a97", 0x275B, 392), (0x7C, "a98", 0x275C, 392),
    (0x7D, "a99", 0x275D, 668), (0x7E, "a100", 0x275E, 668), (0x80, "a89", 0x2768, 390),
    (0x81, "a90", 0x2769, 390), (0x82, "a93", 0x276A, 317), (0x83, "a94", 0x276B, 317),
    (0x84, "a91", 0x276C, 276), (0x85, "a92", 0x276D, 276), (0x86, "a205", 0x276E, 509),
    (0x87, "a85", 0x276F, 509), (0x88, "a206", 0x2770, 410), (0x89, "a86", 0x2771, 410),
    (0x8A, "a87", 0x2772, 234), (0x8B, "a88", 0x2773, 234), (0x8C, "a95", 0x2774, 334),
    (0x8D, "a96", 0x2775, 334), (0xA1, "a101", 0x2761, 732), (0xA2, "a102", 0x2762, 544),
    (0xA3, "a103", 0x2763, 544), (0xA4, "a104", 0x2764, 910), (0xA5, "a106", 0x2765, 667),
    (0xA6, "a107", 0x2766, 760), (0xA7, "a108", 0x2767, 760), (0xA8, "a112", 0x2663, 776),
    (0xA9, "a111", 0x2666, 595), (0xAA, "a110", 0x2665, 694), (0xAB, "a109", 0x2660, 626),
    (0xAC, "a120", 0x2460, 788), (0xAD, "a121", 0x2461, 788), (0xAE, "a122", 0x2462, 788),
    (0xAF, "a123", 0x2463, 788), (0xB0, "a124", 0x2464, 788), (0xB1, "a125", 0x2465, 788),
    (0xB2, "a126", 0x2466, 788), (0xB3, "a127", 0x2467, 788), (0xB4, "a128", 0x2468, 788),
    (0xB5, "a129", 0x2469, 788), (0xB6, "a130", 0x2776, 788), (0xB7, "a131", 0x2777, 788),
    (0xB8, "a132", 0x2778, 788), (0xB9, "a133", 0x2779, 788), (0xBA, "a134", 0x277A, 788),
    (0xBB, "a135", 0x277B, 788), (0xBC, "a136", 0x277C, 788), (0xBD, "a137", 0x277D, 788),
    (0xBE, "a138", 0x277E, 788), (0xBF, "a139", 0x277F, 788), (0xC0, "a140", 0x2780, 788),
    (0xC1, "a141", 0x2781, 788), (0xC2, "a142", 0x2782, 788), (0xC3, "a143", 0x2783, 788),
    (0xC4, "a144", 0x2784, 788), (0xC5, "a145", 0x2785, 788), (0xC6, "a146", 0x2786, 788),
    (0xC7, "a147", 0x2787, 788), (0xC8, "a148", 0x2788, 788), (0xC9, "a149", 0x2789, 788),
    (0xCA, "a150", 0x278A, 788), (0xCB, "a151", 0x278B, 788), (0xCC, "a152", 0x278C, 788),
    (0xCD, "a153", 0x278D, 788), (0xCE, "a154", 0x278E, 788), (0xCF, "a155", 0x278F, 788),
    (0xD0, "a156", 0x2790, 788), (0xD1, "a157", 0x2791, 788), (0xD2, "a158", 0x2792, 788),
    (0xD3, "a159", 0x2793, 788), (0xD4, "a160", 0x2794, 894), (0xD5, "a161", 0x2192, 838),
    (0xD6, "a163", 0x2194, 1016), (0xD7, "a164", 0x2195, 458), (0xD8, "a196", 0x2798, 748),
    (0xD9, "a165", 0x2799, 924), (0xDA, "a192", 0x279A, 748), (0xDB, "a166", 0x279B, 918),
    (0xDC, "a167", 0x279C, 927), (0xDD, "a168", 0x279D, 928), (0xDE, "a169", 0x279E, 928),
    (0xDF, "a170", 0x279F, 834), (0xE0, "a171", 0x27A0, 873), (0xE1, "a172", 0x27A1, 828),
    (0xE2, "a173", 0x27A2, 924), (0xE3, "a162", 0x27A3, 924), (0xE4, "a174", 0x27A4, 917),
    (0xE5, "a175", 0x27A5, 930), (0xE6, "a176", 0x27A6, 931), (0xE7, "a177", 0x27A7, 463),
    (0xE8, "a178", 0x27A8, 883), (0xE9, "a179", 0x27A9, 836), (0xEA, "a193", 0x27AA, 836),
    (0xEB, "a180", 0x27AB, 867), (0xEC, "a199", 0x27AC, 867), (0xED, "a181", 0x27AD, 696),
    (0xEE, "a200", 0x27AE, 696), (0xEF, "a182", 0x27AF, 874), (0xF1, "a201", 0x27B1, 874),
    (0xF2, "a183", 0x27B2, 760), (0xF3, "a184", 0x27B3, 946), (0xF4, "a197", 0x27B4, 771),
    (0xF5, "a185", 0x27B5, 865), (0xF6, "a194", 0x27B6, 771), (0xF7, "a198", 0x27B7, 888),
    (0xF8, "a186", 0x27B8, 967), (0xF9, "a195", 0x27B9, 888), (0xFA, "a187", 0x27BA, 831),
    (0xFB, "a188", 0x27BB, 873), (0xFC, "a189", 0x27BC, 927), (0xFD, "a190", 0x27BD, 970),
    (0xFE, "a191", 0x27BE, 918),
];

/// A page that shows each code of `codes` on a line of its own, 10 units large.
fn page(font: &str, codes: impl Iterator<Item = u8>) -> PdfDocument {
    let content: String = codes
        .enumerate()
        .map(|(line, code)| format!("BT /F1 10 Tf 1 0 0 1 50 {} Tm <{code:02X}> Tj ET\n", 20 + 20 * line))
        .collect();
    PdfDocument::from_bytes(write_pdf(&[
        obj(1, "<< /Type /Catalog /Pages 2 0 R >>"),
        obj(2, "<< /Type /Pages /Kids [3 0 R] /Count 1 >>"),
        obj(
            3,
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 300 5000] /Contents 4 0 R \
             /Resources << /Font << /F1 5 0 R >> >> >>",
        ),
        stream(4, content.as_bytes()),
        obj(5, &format!("<< /Type /Font /Subtype /Type1 {font} >>")),
    ]))
    .unwrap()
}

/// By line, the character read there and its advance in thousandths of an em.
fn read(doc: &PdfDocument) -> std::collections::BTreeMap<usize, (char, f32)> {
    let glyphs = doc.extract_chars(0).unwrap();
    let line = |y: f32| ((y - 20.0) / 20.0).round() as usize;
    glyphs.iter().map(|c| (line(c.origin_y), (c.char, c.advance_width * 100.0))).collect()
}

/// No Dart battery sees it: the advance of a single glyph is in no result the
/// package returns, and a wrong character may read right through a `/ToUnicode`.
#[test]
fn every_code_of_the_symbol_fonts_reads_and_advances_as_adobes_files_say() {
    for (font, rows) in [("Symbol", &SYMBOL[..]), ("ZapfDingbats", &DINGBATS[..])] {
        let doc = page(&format!("/BaseFont /{font}"), rows.iter().map(|row| row.0));
        let got = read(&doc);
        let wrong: Vec<String> = rows
            .iter()
            .enumerate()
            .filter_map(|(line, (code, name, want, wx))| {
                let want = char::from_u32(*want).unwrap();
                let seen = got.get(&line).copied();
                let right = seen.is_some_and(|(c, w)| c == want && (w - f32::from(*wx)).abs() < 0.1);
                (!right).then(|| format!("{code:02X} {name}: {seen:?}, not {want:?} {wx}"))
            })
            .collect();
        assert!(wrong.is_empty(), "{font}, {} codes: {wrong:#?}", wrong.len());
    }
}

/// A glyph name in `/Differences` puts that glyph at the code, with its width.
#[test]
fn a_named_glyph_of_symbol_reads_as_its_name() {
    let doc = page(
        "/BaseFont /Symbol /Encoding << /Type /Encoding /Differences [65 /alpha /arrowright /Omega] >>",
        b"ABCa".iter().copied(),
    );
    let want = [('\u{3B1}', 631.0), ('\u{2192}', 987.0), ('\u{3A9}', 768.0), ('\u{3B1}', 631.0)];
    let got: Vec<(char, f32)> = read(&doc).into_values().collect();
    assert_eq!(got.len(), want.len());
    for ((c, w), (want, wx)) in got.iter().zip(want) {
        assert!(*c == want && (w - wx).abs() < 0.1, "{c:?} {w}, not {want:?} {wx}");
    }
}
