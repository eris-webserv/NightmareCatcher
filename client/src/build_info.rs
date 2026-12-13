#[cfg(feature = "nottester")]
pub const EXPIRES: Option<u64> = Some(byold_build_info::expiry(env!("BYOLD_EXPIRES", "Use installer/build.py --nottester or set BYOLD_EXPIRES")));
#[cfg(not(feature = "nottester"))]
pub const EXPIRES: Option<u64> = None;

pub fn current() -> byold_build_info::BuildInfo {
    const REVISION: &str = "b2.2";
    let (version, build) = nc_connection::version();
    let mut info = byold_build_info::BuildInfo::new(
        format!("{version}.{build}-{REVISION}"),
        byold_build_info::flags!("rc", "rc2", "debug", "tracy", "nottester"),
    );
    info.expires = EXPIRES;
    info
}
