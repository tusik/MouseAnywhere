use super::{icon_pixels, Action, Labels, ICON_SIZE};
use ksni::{
    blocking::{Handle, TrayMethods},
    menu::StandardItem,
    MenuItem,
};

pub(super) struct MenuHandle(Handle<Indicator>);

impl MenuHandle {
    pub fn new(
        send: impl Fn(Action) + Send + Sync + 'static,
    ) -> Result<Self, Box<dyn std::error::Error>> {
        let tray = Indicator {
            send: Box::new(send),
            labels: Labels {
                title: "MouseAnywhere".into(),
                show: "Show MouseAnywhere",
                stop: "Stop sharing",
                quit: "Quit MouseAnywhere",
                running: false,
            },
        };
        Ok(Self(tray.spawn()?))
    }

    pub fn update(&self, labels: Labels) {
        self.0.update(|tray| tray.labels = labels);
    }

    pub fn closed(&self) -> bool {
        self.0.is_closed()
    }
}

struct Indicator {
    send: Box<dyn Fn(Action) + Send + Sync>,
    labels: Labels,
}

impl ksni::Tray for Indicator {
    fn id(&self) -> String {
        "MouseAnywhere".into()
    }
    fn title(&self) -> String {
        self.labels.title.clone()
    }
    fn icon_pixmap(&self) -> Vec<ksni::Icon> {
        let mut data = icon_pixels(false);
        for rgba in data.as_chunks_mut::<4>().0 {
            rgba.rotate_right(1); // StatusNotifierItem uses ARGB.
        }
        vec![ksni::Icon {
            width: ICON_SIZE as i32,
            height: ICON_SIZE as i32,
            data,
        }]
    }
    fn activate(&mut self, _: i32, _: i32) {
        (self.send)(Action::Show);
    }
    fn watcher_offline(&self, _: ksni::OfflineReason) -> bool {
        (self.send)(Action::Show);
        false
    }
    fn menu(&self) -> Vec<MenuItem<Self>> {
        vec![
            StandardItem {
                label: self.title(),
                enabled: false,
                ..Default::default()
            }
            .into(),
            StandardItem {
                label: self.labels.show.into(),
                activate: Box::new(|tray: &mut Self| (tray.send)(Action::Show)),
                ..Default::default()
            }
            .into(),
            StandardItem {
                label: self.labels.stop.into(),
                enabled: self.labels.running,
                activate: Box::new(|tray: &mut Self| (tray.send)(Action::Stop)),
                ..Default::default()
            }
            .into(),
            MenuItem::Separator,
            StandardItem {
                label: self.labels.quit.into(),
                activate: Box::new(|tray: &mut Self| (tray.send)(Action::Quit)),
                ..Default::default()
            }
            .into(),
        ]
    }
}
