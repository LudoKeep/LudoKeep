use super::*;

const POPULAR: [(&str, &str, &[u8]); 4] = [
    (
        "drive",
        "Google Drive",
        include_bytes!("icons/google-drive-2020.png"),
    ),
    ("dropbox", "Dropbox", include_bytes!("icons/dropbox.png")),
    (
        "onedrive",
        "OneDrive",
        include_bytes!("icons/microsoft-onedrive.png"),
    ),
    (
        "s3",
        "S3 and compatible",
        include_bytes!("icons/aws-s3.png"),
    ),
];

pub(super) fn picker(
    ui: &mut Ui,
    list: &[Provider],
    filter: &mut String,
    custom: &mut bool,
) -> Option<String> {
    ui.heading("Choose your storage");
    ui.add_space(4.);
    ui.add(
        TextEdit::singleline(filter)
            .hint_text("Search providers")
            .desired_width(f32::INFINITY)
            .margin(vec2(10., 8.)),
    );
    let needle = filter.trim().to_lowercase();
    let mut selection = None;
    if needle.is_empty() {
        let width = (ui.available_width() - ui.spacing().item_spacing.x) / 2.;
        Grid::new("quick-connect")
            .num_columns(2)
            .min_col_width(width)
            .show(ui, |ui| {
                let mut count = 0;
                for (name, title, data) in POPULAR {
                    if !list.iter().any(|p| p.name == name) {
                        continue;
                    }
                    let handle = ui
                        .ctx()
                        .data_mut(|d| d.get_temp::<TextureHandle>(Id::new(("provider", name))));
                    let handle = handle.unwrap_or_else(|| {
                        let handle = tex(
                            ui.ctx(),
                            image::load_from_memory(data).expect("bundled provider icon"),
                        );
                        ui.ctx().data_mut(|d| {
                            d.insert_temp(Id::new(("provider", name)), handle.clone())
                        });
                        handle
                    });
                    let size = handle.size_vec2();
                    let logo = Image::new((handle.id(), size * (26. / size.max_elem())));
                    if ui
                        .add_sized(
                            [width, 56.],
                            Button::image_and_text(logo, title).corner_radius(10.),
                        )
                        .clicked()
                    {
                        selection = Some(name.into());
                    }
                    count += 1;
                    if count % 2 == 0 {
                        ui.end_row();
                    }
                }
            });
    }
    ui.checkbox(custom, "Advanced setup and custom OAuth credentials");
    ui.separator();
    let mut count = 0;
    for p in list {
        if needle.is_empty() && POPULAR.iter().any(|(name, _, _)| *name == p.name) {
            continue;
        }
        let label = match p.name.as_str() {
            "local" => "Local folder or mounted drive",
            "webdav" => "WebDAV / Nextcloud",
            "s3" => "Amazon S3 / Cloudflare R2",
            _ => p.description.split(" including ").next().unwrap_or(&p.name),
        };
        if !format!("{} {} {}", p.name, p.description, label)
            .to_lowercase()
            .contains(&needle)
        {
            continue;
        }
        count += 1;
        if ui
            .add_sized([ui.available_width(), 36.], Button::new(label).truncate())
            .on_hover_text(&p.description)
            .clicked()
        {
            selection = Some(p.name.clone());
        }
    }
    if count == 0 && !needle.is_empty() {
        ui.label("No providers match. Try another name.");
    }
    selection
}
