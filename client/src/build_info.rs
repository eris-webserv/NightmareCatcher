pub fn current() -> byold_build_info::BuildInfo {
    const REVISION: &str = "a2.2";
    let (version, build) = nc_connection::version();
    byold_build_info::BuildInfo::new(
        format!("{version}.{build}-{REVISION}"),
        byold_build_info::flags!("rc", "rc2", "debug", "tracy"),
    )
}
