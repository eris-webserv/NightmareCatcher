use crate::warning_ui::{self,Icon};
use eframe::egui::{self,Color32,RichText};

#[derive(Clone,Copy)]
pub enum Warning { NotTester(u64), Reference, Debug, Tracy, Fonts }

impl Warning {
    pub fn title(self) -> &'static str {
        match self { Self::NotTester(_) => "Installing a not-tester build", Self::Reference => "Installing a Reference Client", Self::Debug => "Installing a Debug build", Self::Tracy => "Installing a Tracy build", Self::Fonts => "Microsoft Fonts" }
    }
    pub fn body(self, ui: &mut egui::Ui) {
        let mut paragraph = |spans: &[RichText]| {
            let mut job = egui::text::LayoutJob::default();
            for span in spans {
                span.clone().append_to(&mut job,ui.style(),egui::FontSelection::Default,egui::Align::Center);
            }
            ui.label(job);
            ui.add_space(4.0);
        };
        match self {
            Self::NotTester(expires) => {
                paragraph(&[RichText::new("You assume all liability. Bug reports will not be accepted.")]);
                paragraph(&[RichText::new(format!("This build will expire and become unopenable on {} (end of day UTC).", byold::expiry_date(expires)))]);
            }
            Self::Reference => {
                paragraph(&[RichText::new("The BYOLD reference client is an unfinished, untested, and unapproved build.")]);
                paragraph(&[
                    RichText::new("This client is not approved for use on public servers.").strong(),
                    RichText::new(" You assume all liability for using this build."),
                ]);
            }
            Self::Debug => {
                paragraph(&[RichText::new("The build you are installing is compiled as a Debug build.")]);
                paragraph(&[RichText::new("Certain developer features indicated by the Debug icon will be available. However, this build may have worse performance and is also generally not approved for usage.")]);
                paragraph(&[RichText::new("You assume all liability for using this build.")]);
            }
            Self::Tracy => {
                paragraph(&[RichText::new("The build you are installing has Tracy compiled in for performance metrics.")]);
                paragraph(&[RichText::new("In the event that you want to view the client performance metrics, you can access them on the default Tracy port.")]);
            }
            Self::Fonts => {
                paragraph(&[RichText::new("Certain games on BYOND expect you to have a set of Microsoft fonts that NC cannot redistribute.")]);
                paragraph(&[RichText::new("If you would like to download these fonts then you can choose Download Fonts.")]);
                paragraph(&[
                    RichText::new("If you have an existing folder ("),
                    RichText::new("drive_c/windows/Fonts").color(Color32::WHITE),
                    RichText::new(" in a Wineprefix with "),
                    RichText::new("allfonts").code(),
                    RichText::new(" installed), you can select the folder directly."),
                ]);
                paragraph(&[RichText::new("Closing this popup will continue without downloading these fonts.")]);
            }
        }
    }
    pub fn icon(self) -> Icon { match self { Self::NotTester(_) | Self::Reference | Self::Fonts => Icon::Warning, Self::Debug | Self::Tracy => Icon::Debug } }
    pub fn colors(self) -> [Color32;2] { match self { Self::NotTester(_) => [Color32::from_rgb(175, 32, 38), Color32::WHITE], Self::Reference => warning_ui::BLUE, Self::Debug | Self::Tracy | Self::Fonts => warning_ui::YELLOW } }
}
