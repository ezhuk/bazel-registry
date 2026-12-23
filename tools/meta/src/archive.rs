use anyhow::{Context, Result};
use base64::{Engine, engine::general_purpose::STANDARD};
use flate2::read::GzDecoder;
use sha2::{Digest, Sha256};
use std::io::{self, Read};
use std::path::{Path, PathBuf};

#[derive(Debug)]
pub struct Archive {
    pub url: String,
    pub integrity: String,
    pub source: PathBuf,
}

struct HashReader<R> {
    reader: R,
    hash: Sha256,
}

impl<R: Read> Read for HashReader<R> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        let n = self.reader.read(buffer)?;

        self.hash.update(&buffer[..n]);

        Ok(n)
    }
}

impl Archive {
    pub fn download(url: String, directory: &Path) -> Result<Self> {
        let mut response = ureq::get(&url)
            .call()
            .with_context(|| format!("Failed to download {url}"))?;

        let mut reader = HashReader {
            reader: response.body_mut().as_reader(),
            hash: Sha256::new(),
        };

        let source = directory.join("source");
        let mut decoder = GzDecoder::new(&mut reader);

        tar::Archive::new(&mut decoder)
            .unpack(&source)
            .context("Failed to extract archive")?;

        io::copy(&mut decoder, &mut io::sink())?;
        io::copy(&mut reader, &mut io::sink())?;

        let integrity = format!("sha256-{}", STANDARD.encode(reader.hash.finalize()));

        Ok(Self {
            url,
            integrity,
            source,
        })
    }
}
