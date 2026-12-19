// SPDX-License-Identifier: GPL-2.0-only
//! v1 只接受固定顺序的七个成员，包中没有目标路径、下载地址、执行命令或可变信任根。
use super::{Error, Result, Version};
use base64::{Engine, engine::general_purpose::STANDARD};
use flate2::bufread::ZlibDecoder;
use ring::signature::{ECDSA_P256_SHA256_FIXED, UnparsedPublicKey};
use sha2::{Digest, Sha256};
use std::{
    fs::File,
    io::{Read, Seek, SeekFrom, Write},
};

pub(super) const FILES: [&str; 7] = [
    "NekoClipDesktop.exe",
    "请先阅读.txt",
    "LICENSE",
    "licenses/LINKING-EXCEPTION.txt",
    "NOTICE.txt",
    "licenses/idevice.txt",
    "licenses/dependencies.txt",
];
pub(super) const MAX: u64 = 32 * 1024 * 1024;
pub(super) const MAGIC: &[u8] = b"NekoClip/desktop/windows-x64/stable/1\n";
pub(super) const HEADER: usize = MAGIC.len() + 12 + 4 + 32 + FILES.len() * 36;
const START: u64 = HEADER as u64 + 64;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Member {
    pub len: u64,
    pub sha: [u8; 32],
}
#[derive(Debug)]
pub(super) struct Package {
    pub version: Version,
    pub members: [Member; FILES.len()],
    file: File,
    compressed: u64,
}

pub(super) fn public_key() -> Result<Vec<u8>> {
    STANDARD
        .decode(include_str!("../../../update/publisher.pub").trim())
        .map_err(|_| Error::Signature)
}

pub(super) fn hash(reader: &mut impl Read, n: u64) -> Result<[u8; 32]> {
    let mut dig = Sha256::new();
    if std::io::copy(&mut reader.take(n), &mut dig)? != n {
        return Err(Error::Signature);
    }
    Ok(dig.finalize().into())
}

impl Package {
    // 调用者必须持有禁止写入和删除的同一个文件句柄，直到解包结束。
    pub fn verify(mut file: File, key: &[u8]) -> Result<Self> {
        let len = file.metadata()?.len();
        if !(START + 1..=MAX).contains(&len) {
            return Err(Error::Signature);
        }
        let mut header = [0; HEADER];
        let mut sig = [0; 64];
        file.read_exact(&mut header)?;
        file.read_exact(&mut sig)?;
        let invalid = |_| Error::Signature;
        UnparsedPublicKey::new(&ECDSA_P256_SHA256_FIXED, key)
            .verify(&header, &sig)
            .map_err(invalid)?;
        let mut fields = header.strip_prefix(MAGIC).ok_or(Error::Signature)?;
        fn number(r: &mut &[u8]) -> Result<u32> {
            let mut bytes = [0; 4];
            r.read_exact(&mut bytes)?;
            Ok(u32::from_le_bytes(bytes))
        }
        let version = Version([
            number(&mut fields)?,
            number(&mut fields)?,
            number(&mut fields)?,
        ]);
        let compressed = u64::from(number(&mut fields)?);
        let mut checksum = [0; 32];
        fields.read_exact(&mut checksum)?;
        if !version.valid() || compressed + START != len || hash(&mut file, compressed)? != checksum
        {
            return Err(Error::Signature);
        }
        let mut members = [Member {
            len: 0,
            sha: [0; 32],
        }; FILES.len()];
        let mut total = 0;
        for part in &mut members {
            part.len = u64::from(number(&mut fields)?);
            total += part.len;
            if part.len == 0 || total > MAX {
                return Err(Error::Signature);
            }
            fields.read_exact(&mut part.sha)?;
        }
        Ok(Self {
            version,
            members,
            file,
            compressed,
        })
    }

    // 只有验过签名和压缩体摘要的字节才进入解压器。逐项限长、核对摘要，不在内存展开整包。
    pub fn extract(&mut self, mut create: impl FnMut(usize) -> Result<File>) -> Result<()> {
        self.file.seek(SeekFrom::Start(START))?;
        let mut input = ZlibDecoder::new(std::io::BufReader::new(&mut self.file));
        let mut buf = vec![0u8; 64 * 1024];
        for (index, member) in self.members.iter().enumerate() {
            let mut out = create(index)?;
            let mut dig = Sha256::new();
            let mut left = member.len as usize;
            while left != 0 {
                let chunk = left.min(buf.len());
                input
                    .read_exact(&mut buf[..chunk])
                    .map_err(|_| Error::Signature)?;
                dig.update(&buf[..chunk]);
                out.write_all(&buf[..chunk])?;
                left -= chunk;
            }
            if <[u8; 32]>::from(dig.finalize()) != member.sha {
                return Err(Error::Signature);
            }
            out.sync_all()?;
        }
        if input.read(&mut [0])? != 0 || input.total_in() != self.compressed {
            return Err(Error::Signature);
        }
        Ok(())
    }
}
