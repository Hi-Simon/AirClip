// SPDX-License-Identifier: GPL-2.0-only
//! 构建时核过摘要的公开资源。映像构建号与手机系统版本分别维护。
pub const BUILD: &str = "27B52";
pub const ID: &str = "com.apple.MobileAsset.DDI";
pub const VERSION: &str = "27.2.52.0";
pub const REVISION: &str = "a9ae4c1c47105d195d860badf04c0e2a835b99d8";
pub const CERT_REVISION: &str = "686038f6795fcc88f51b86f98f8286dadf678fc1";
#[derive(Clone, Copy)]
pub struct Artifact {
    pub name: &'static str,
    pub size: usize,
    pub digest: &'static str,
    pub blob: &'static str,
}
pub const ROOT: Artifact = Artifact {
    name: "AppleIncRootCertificate.cer",
    size: 1215,
    digest: "B0B1730ECBC7FF4505142C49F1295E6EDA6BCAED7E2C68C5BE91B5A11001F024",
    blob: "",
};
pub const CRYPTEX: [Artifact; 5] = [
    Artifact {
        name: "BuildManifest.plist",
        size: 804097,
        digest: "565DF5C2308871121C634151194C626C13C148EE0D6B2F83795386EAABC3C8EFB1079E5ED636470A6FA70E605C293F18",
        blob: "8a1bdfb94677db0a935749c1daa57ffa0bd4b569",
    },
    Artifact {
        name: "Image.dmg.cryptex_info",
        size: 428,
        digest: "852A4CF24B6D4B4BF942C31DA88BCA938F6E5F8B4F661096B80B4411944FA53485F3B2A1CE0F160348BBFA91D9D43B36",
        blob: "9be13ce00289d8cc46315ed7f975a89be3af9dd1",
    },
    Artifact {
        name: "Image.dmg.root_hash",
        size: 229,
        digest: "326E563A2AFB2CDB5365F77DC6834B82BCB3982809E8DDA2DF1416C8887DAD295A42D22E28CFBE3703609556CA361B5C",
        blob: "85fc5c4d3be2226e9197bfa339a5ad5b7eb61a5c",
    },
    Artifact {
        name: "Image.dmg.trustcache",
        size: 1851,
        digest: "B6A8BBADBD2F90A09215FE6CE61E7AE37EAA4C1914098120AE714BFF4095E4A9837C768C925959FBFDB82ADC81C000D1",
        blob: "c82e227c779a726cf7a8ebf4a12d807d3d0d9ac4",
    },
    Artifact {
        name: "Image.dmg",
        size: 17239040,
        digest: "BFC0F37B6ACED0DAC290B870C7813EB4B2656ACAA3E69238AB6AF24CAEB52581190DD3011F622F61A8F06A31D8AD04A7",
        blob: "dd404fd2770097e3b0799b02ca8fdecb077b3af0",
    },
];
pub const PERSONALIZED: [Artifact; 3] = [
    Artifact {
        name: "BuildManifest.plist",
        size: 800656,
        digest: "0278FC62BBD688C04E5D2ECE82B358592369461B50FF6E7A1C8BF5699A0A741F0E6F0AA3194AE7BED41F91D8F2ACC5B6",
        blob: "ecd4f63bc38be1682b3f9f52e82cff63dfa5057f",
    },
    Artifact {
        name: "Image.dmg",
        size: 17084416,
        digest: "070DE37B20D5EFED636B4E98CD15C511A5E1A3B2B22408D649F7EBBB62E09964E357DED59B0E3BF2B04599E9A38DF092",
        blob: "1e1f423fa6db5570fa8c00c683ce77cda14e8b99",
    },
    Artifact {
        name: "Image.dmg.trustcache",
        size: 1851,
        digest: "72C209155ACB3C693F070441B49389A5AF073FF4E4877B6550517BC672306BE5701CDF4659D45DF20F8D948C06B90322",
        blob: "5d313bf7958c3f482a556d13cf6c6f22a0012835",
    },
];
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ImageKind {
    Cryptex,
    Personalized,
}
impl ImageKind {
    pub fn name(self) -> &'static str {
        match self {
            Self::Cryptex => "Cryptex",
            Self::Personalized => "Personalized",
        }
    }
    pub fn files(self) -> &'static [Artifact] {
        match self {
            Self::Cryptex => &CRYPTEX,
            Self::Personalized => &PERSONALIZED,
        }
    }
    pub fn shipped(self) -> &'static str {
        match self {
            Self::Cryptex => "ddi",
            Self::Personalized => "ddi-personalized",
        }
    }
}
