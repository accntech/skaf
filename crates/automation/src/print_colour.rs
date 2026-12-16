//! App-managed print colour for `doc_print` (`color_management` app) and the installed printer
//! profiles it can name (`print_color_profiles`).

use baya_pdf_engine::print::colour::{self, Intent, ManagedColour, PrinterProfile};
use serde_json::{Value, json};

use crate::{Args, Automation, Result, failed};

use super::printing::bad;
use crate::file_access::Access;
impl Automation {
    pub(crate) fn managed_colour(&self, a: &Args) -> Result<Option<ManagedColour>> {
        match a.opt_str("color_management")? {
            None | Some("printer") => {
                for field in ["color_profile", "rendering_intent", "black_point_compensation"] {
                    if a.get(field).is_some() {
                        return Err(bad(format!("{field} needs color_management app")));
                    }
                }
                return Ok(None);
            }
            Some("app") => {}
            Some(other) => return Err(bad(format!("unknown color_management {other:?}: printer (the printer manages colour) or app"))),
        }
        let key = a
            .opt_str("color_profile")?
            .ok_or_else(|| bad("color_management app needs color_profile: an ICC file or a name from print_color_profiles"))?;
        let intent = a
            .opt_str("rendering_intent")?
            .map(|s| Intent::parse(s).ok_or_else(|| bad(format!("unknown rendering_intent {s:?}: perceptual, relative, saturation or absolute"))))
            .transpose()?
            .unwrap_or(Intent::RelativeColorimetric);
        let black_point = a.opt_bool("black_point_compensation")? != Some(false);
        Ok(Some(ManagedColour { intent, black_point, profile: self.printer_profile(key)? }))
    }
    fn printer_profile(&self, name: &str) -> Result<PrinterProfile> {
        let check = self.resolve_for(name, Access::Read, true);
        if let Ok(path) = check.as_ref()
            && path.is_file()
        {
            return PrinterProfile::read(path).map_err(bad);
        }
        let available = self.installed_profiles();
        if let Ok(list) = available.as_ref()
            && let Some(entry) = colour::find_installed(list, name)
        {
            let path = self.resolve_for(entry.path.to_str().ok_or_else(|| bad("invalid profile path"))?, Access::Read, true)?;
            return PrinterProfile::read(&path).map_err(failed);
        }
        check?;
        available?;
        Err(bad(format!("color_profile {name:?} is neither an installed profile (print_color_profiles) nor an ICC file")))
    }
    fn installed_profiles(&self) -> Result<Vec<colour::InstalledProfile>> {
        let folder = match (&self.roots, &self.root) {
            (Some(grant), _) => grant
                .read_root()
                .ok_or_else(|| failed("automation filesystem access is not granted: read authority is absent: installed colour profiles"))?,
            (None, Some(path)) => path.as_path(),
            _ => return Ok(colour::installed_profiles()),
        };
        let dir = self.resolve_for(folder.to_str().ok_or_else(|| failed("invalid profile folder"))?, Access::Read, true)?;
        Ok(colour::installed_profiles_where(&[dir], &|p| self.readable(p)))
    }
    pub(crate) fn print_color_profiles(&self) -> Result<Value> {
        let profiles = self.installed_profiles()?;
        let mut rows = Vec::with_capacity(profiles.len());
        for profile in profiles {
            let space = if profile.gray { "gray" } else { "rgb" };
            rows.push(json!({"color_space":space,"name":profile.name,"path":profile.path.to_string_lossy()}))
        }
        Ok(json!({"profiles":rows,"count":rows.len()}))
    }
}
