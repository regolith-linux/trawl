use std::collections::HashMap;
use zbus::{proxy, Result};

#[proxy(
    default_service = "org.regolith.Trawl",
    default_path = "/org/regolith/Trawl",
    interface = "org.regolith.trawl1"
)]
pub trait ResourceManager {
    fn load(&self, path: &str, nocpp: bool) -> Result<()>;
    fn merge(&self, path: &str, nocpp: bool) -> Result<()>;
    fn load_cpp(&self, path: &str, cpp: &str, args: &str) -> Result<()>;
    fn merge_cpp(&self, path: &str, cpp: &str, args: &str) -> Result<()>;
    fn load_cpp_argv(&self, path: &str, cpp: &str, args: &[String]) -> Result<()>;
    fn merge_cpp_argv(&self, path: &str, cpp: &str, args: &[String]) -> Result<()>;
    fn load_text(&self, text: &str) -> Result<()>;
    fn merge_text(&self, text: &str) -> Result<()>;
    fn query(&self, q: &str) -> Result<String>;
    fn get_resource(&self, key: &str) -> Result<String>;
    fn lookup_resource(&self, key: &str) -> Result<(bool, String)>;
    fn set_resource(&self, key: String, value: String) -> Result<()>;
    fn add_resource(&self, key: String, value: String) -> Result<()>;
    fn remove_one(&self, key: &str) -> Result<()>;
    fn remove_all(&self) -> Result<()>;

    #[zbus(property)]
    fn resources(&self) -> Result<HashMap<String, String>>;
}
