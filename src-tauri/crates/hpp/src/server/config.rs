//! 配置中的秘密不参与错误消息或就绪日志。
use super::access::Access;
use std::{env, io, path::PathBuf, sync::Arc};

pub(super) struct Config {
    pub bind: String,
    pub data_dir: PathBuf,
    pub static_dir: PathBuf,
    pub access: Arc<Access>,
}

impl Config {
    pub fn from_env() -> io::Result<Self> {
        let required = |key| {
            env::var(key)
                .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, format!("必须设置 {key}")))
        };
        let access = Access::new(
            &required("HGHUB_USERNAME")?,
            &required("HGHUB_PASSWORD")?,
            &required("HGHUB_PUBLIC_ORIGIN")?,
        )?;
        let static_dir = PathBuf::from(env::var_os("HGHUB_STATIC_DIR").unwrap_or("dist".into()));
        if !static_dir.join("index.html").is_file() {
            return Err(io::Error::new(
                io::ErrorKind::NotFound,
                "HGHUB_STATIC_DIR 必须包含 index.html",
            ));
        }
        Ok(Self {
            bind: env::var("HGHUB_BIND").unwrap_or_else(|_| "127.0.0.1:8080".into()),
            data_dir: PathBuf::from(env::var_os("HGHUB_DATA_DIR").unwrap_or("data".into())),
            static_dir,
            access: Arc::new(access),
        })
    }
}
