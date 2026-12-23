use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum InterfaceDesign {
    Cabinet,
    Editorial,
    Atlas,
    #[default]
    #[serde(other)]
    Classic,
}

impl InterfaceDesign {
    pub const OPTIONS: [Self; 4] = [Self::Classic, Self::Cabinet, Self::Editorial, Self::Atlas];

    pub fn index(self) -> i32 {
        match self {
            Self::Classic => 0,
            Self::Cabinet => 1,
            Self::Editorial => 2,
            Self::Atlas => 3,
        }
    }

    pub fn palette(self, dark: bool) -> Option<&'static [&'static str; 28]> {
        match (self, dark) {
            (Self::Classic, _) => None,
            (Self::Cabinet, false) => Some(&CABINET_LIGHT),
            (Self::Cabinet, true) => Some(&CABINET_DARK),
            (Self::Editorial, false) => Some(&EDITORIAL_LIGHT),
            (Self::Editorial, true) => Some(&EDITORIAL_DARK),
            (Self::Atlas, false) => Some(&ATLAS_LIGHT),
            (Self::Atlas, true) => Some(&ATLAS_DARK),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum InterfaceColorMode {
    System,
    Light,
    Dark,
}

impl InterfaceColorMode {
    pub const OPTIONS: [Self; 3] = [Self::System, Self::Light, Self::Dark];

    pub fn index(self) -> i32 {
        match self {
            Self::System => 0,
            Self::Light => 1,
            Self::Dark => 2,
        }
    }
}

// Order follows PALETTE_NAMES, including the independent record and widget colours.
const CABINET_LIGHT: [&str; 28] = [
    "#EFECE5", "#FFFDF7", "#F7F4ED", "#292E26", "#5C6257", "#42624E", "#DFDBCF",
    "#77528C", "#97543A", "#7C6631", "#367769", "#996122", "#426C8A",
    "#FFFDF7", "#292E26", "#E2EADF", "#365747",
    "#FFFDF7", "#292E26", "#AAA99B", "#42624E", "#DCE7D8", "#FFFDF7", "#42624E", "#FFFDF7",
    "#EAE6DA", "#989D8F", "#42624E",
];
const CABINET_DARK: [&str; 28] = [
    "#262A24", "#2C3029", "#20241F", "#F3EFE3", "#BCC3B3", "#B6D2AE", "#42483D",
    "#CCB2DC", "#DFA68D", "#D9C08B", "#9FCBB7", "#DEB985", "#9ABDDA",
    "#2C3029", "#F3EFE3", "#374638", "#B6D2AE",
    "#2C3029", "#F3EFE3", "#687361", "#B6D2AE", "#465843", "#2C3029", "#B6D2AE", "#1D2C20",
    "#363D33", "#7E8977", "#B6D2AE",
];
const EDITORIAL_LIGHT: [&str; 28] = [
    "#EAEAF2", "#FFFFFF", "#F3F3FA", "#24253A", "#5F6279", "#5844AE", "#DADBE9",
    "#725AC2", "#9D4A77", "#935E34", "#267C70", "#976027", "#456EAF",
    "#FFFFFF", "#24253A", "#EAE5FB", "#523A9B",
    "#FFFFFF", "#24253A", "#A9AAC3", "#5844AE", "#E4DCF9", "#FFFFFF", "#5844AE", "#FFFFFF",
    "#E4E4F0", "#9699B4", "#5844AE",
];
const EDITORIAL_DARK: [&str; 28] = [
    "#212230", "#2B2D3E", "#262838", "#F2F1FF", "#BCBFD8", "#C9BCFF", "#42455B",
    "#BEAAFA", "#E3A0C2", "#E4AE8E", "#86CCBB", "#E5BC87", "#96B9F1",
    "#2B2D3E", "#F2F1FF", "#403565", "#C9BCFF",
    "#2B2D3E", "#F2F1FF", "#666985", "#C9BCFF", "#4E4372", "#2B2D3E", "#C9BCFF", "#231B45",
    "#383A50", "#7F82A0", "#C9BCFF",
];
const ATLAS_LIGHT: [&str; 28] = [
    "#DCEBE8", "#FAFDFB", "#EDF5F3", "#16322F", "#45615D", "#096459", "#C7D9D4",
    "#755B99", "#934B67", "#84612B", "#246D60", "#925928", "#346C8A",
    "#FAFDFB", "#16322F", "#D5EAE2", "#135C50",
    "#FAFDFB", "#16322F", "#8AAC9F", "#096459", "#CDE9DE", "#FAFDFB", "#096459", "#FAFDFB",
    "#DCEAE4", "#81A99A", "#096459",
];
const ATLAS_DARK: [&str; 28] = [
    "#142626", "#1E3836", "#172D2C", "#EDF8EF", "#ACC6B9", "#A4D8C0", "#34524E",
    "#CCA9E1", "#E0A1B3", "#DAC08A", "#89D1B7", "#E4BA83", "#9CBFE4",
    "#1E3836", "#EDF8EF", "#2A4B43", "#A4D8C0",
    "#1E3836", "#EDF8EF", "#55786F", "#A4D8C0", "#375D53", "#1E3836", "#A4D8C0", "#142B23",
    "#294642", "#688C80", "#A4D8C0",
];

#[cfg(windows)]
pub fn system_uses_dark_apps() -> bool {
    use windows_sys::{
        w,
        Win32::System::Registry::{RegGetValueW, HKEY_CURRENT_USER, RRF_RT_REG_DWORD},
    };

    let mut light = 1u32;
    let mut size = size_of::<u32>() as u32;
    let result = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            w!("Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize"),
            w!("AppsUseLightTheme"),
            RRF_RT_REG_DWORD,
            std::ptr::null_mut(),
            (&mut light as *mut u32).cast(),
            &mut size,
        )
    };
    result == 0 && light == 0
}
