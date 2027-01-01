use super::*;

pub(super) fn preview(ui: &Ui, rect: Rect, path: &Path) {
    let painter = ui.painter();
    painter.rect_filled(rect, 6., BG);
    let tex = path.metadata().ok().filter(|m| m.is_file()).and_then(|m| {
        let key = Id::new(("asset-preview", path, m.len(), m.modified().ok()));
        if let Some(value) = ui.data(|d| d.get_temp::<Option<TextureHandle>>(key)) {
            return value;
        }
        let value = load_image(ui.ctx(), path, 300, 200);
        ui.data_mut(|d| d.insert_temp(key, value.clone()));
        value
    });
    if let Some(tex) = tex {
        let size = tex.size_vec2();
        let dst = Rect::from_center_size(
            rect.center(),
            size * (rect.width() / size.x).min(rect.height() / size.y),
        );
        Image::new(&tex).corner_radius(5.).paint_at(ui, dst);
    } else {
        painter.text(
            rect.center(),
            Align2::CENTER_CENTER,
            "\u{e2ca}",
            face("icons", 26.),
            MUTED,
        );
    }
}
