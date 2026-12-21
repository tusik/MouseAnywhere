// Each sharing session uses a private bus connection. Dropping it also cancels
// pending permission prompts, including those without a session handle yet.
use super::Result;
use futures_lite::StreamExt;
use std::{collections::HashMap, os::fd::OwnedFd};
use zbus::{
    proxy::SignalStream,
    zvariant::{ObjectPath, OwnedObjectPath, OwnedValue, Value},
    Connection, Proxy,
};

const SERVICE: &str = "org.freedesktop.portal.Desktop";
const PATH: &str = "/org/freedesktop/portal/desktop";
const CAPTURE: &str = "org.freedesktop.portal.InputCapture";
const REMOTE: &str = "org.freedesktop.portal.RemoteDesktop";
const INPUT: u32 = 1 | 2; // keyboard and pointer only

type Options<'a> = HashMap<&'static str, Value<'a>>;
pub(super) type Response = HashMap<String, OwnedValue>;

pub(super) struct Portal {
    api: Proxy<'static>,
    path: OwnedObjectPath,
    pub closed: SignalStream<'static>,
    pub signals: SignalStream<'static>,
}

fn token() -> String {
    format!("mouse_{}", rand::random::<u64>())
}

fn handle(mut response: Response) -> Result<OwnedObjectPath> {
    let value = response.remove("session_handle").ok_or("missing session")?;
    // RemoteDesktop historically returned a string, InputCapture an object path.
    if let Ok(path) = <&str>::try_from(&value) {
        return Ok(ObjectPath::try_from(path)?.to_owned().into());
    }
    Ok(value.try_into()?)
}

async fn request(
    api: &Proxy<'_>,
    method: &str,
    session: Option<&OwnedObjectPath>,
    mut options: Options<'_>,
    barriers: Option<(Vec<Options<'_>>, u32)>,
) -> Result<Response> {
    let conn = api.connection();
    let token = token();
    let sender = conn
        .unique_name()
        .ok_or("missing bus name")?
        .as_str()
        .trim_start_matches(':')
        .replace('.', "_");
    let path = format!("{PATH}/request/{sender}/{token}");
    // Subscribe before making the call. A portal can respond immediately.
    let request = Proxy::new(
        conn,
        SERVICE,
        path.as_str(),
        "org.freedesktop.portal.Request",
    )
    .await?;
    let mut signals = request.receive_signal("Response").await?;
    options.insert("handle_token", Value::from(token));
    let reply: OwnedObjectPath = match (session, method) {
        (None, "CreateSession") if api.interface().as_str() == CAPTURE => {
            api.call(method, &("", options)).await?
        }
        (None, "CreateSession") => api.call(method, &(options,)).await?,
        (Some(path), "Start") => api.call(method, &(path, "", options)).await?,
        (Some(path), "SetPointerBarriers") => {
            let (items, set) = barriers.ok_or("missing zone set")?;
            api.call(method, &(path, options, items, set)).await?
        }
        (Some(path), _) => api.call(method, &(path, options)).await?,
        _ => return Err("invalid portal method".into()),
    };
    if reply.as_str() != path {
        return Err("unexpected request path".into());
    }
    let signal = signals.next().await.ok_or("portal disappeared")?;
    let (status, result): (u32, Response) = signal.body().deserialize()?;
    match status {
        0 => Ok(result),
        1 => Err(super::Denied.into()),
        _ => Err(format!("portal {method} failed").into()),
    }
}

impl Portal {
    pub async fn open(conn: Connection, host: bool) -> Result<Self> {
        let api = Proxy::new_owned(
            conn.clone(),
            SERVICE,
            PATH,
            if host { CAPTURE } else { REMOTE },
        )
        .await?;
        let version: u32 = api.get_property("version").await?;
        let mut opts = Options::from([("session_handle_token", Value::from(token()))]);
        let (path, granted) = if host && version < 2 {
            opts.insert("capabilities", INPUT.into());
            let response = request(&api, "CreateSession", None, opts, None).await?;
            let permissions =
                u32::try_from(response.get("capabilities").ok_or("missing capabilities")?)?;
            (handle(response)?, permissions)
        } else {
            let path = if host {
                handle(api.call("CreateSession2", &(opts,)).await?)?
            } else {
                let path = handle(request(&api, "CreateSession", None, opts, None).await?)?;
                request(
                    &api,
                    "SelectDevices",
                    Some(&path),
                    Options::from([("types", INPUT.into())]),
                    None,
                )
                .await?;
                path
            };
            let mut opts = Options::new();
            if host {
                opts.insert("capabilities", INPUT.into());
            }
            let mut started = request(&api, "Start", Some(&path), opts, None).await?;
            let field = if host { "capabilities" } else { "devices" };
            let permissions = u32::try_from(started.remove(field).ok_or("missing device access")?)?;
            (path, permissions)
        };
        if granted & INPUT != INPUT {
            return Err(super::Denied.into());
        }
        let session = Proxy::new_owned(
            conn,
            SERVICE,
            path.clone(),
            "org.freedesktop.portal.Session",
        )
        .await?;
        let closed = session.receive_signal("Closed").await?;
        let signals = api.receive_all_signals().await?;
        Ok(Self {
            api,
            path,
            closed,
            signals,
        })
    }

    pub fn disconnect(&self) {
        let _ = async_io::block_on(self.api.connection().clone().close());
    }

    pub fn ours(&self, path: &OwnedObjectPath) -> bool {
        self.path == *path
    }

    pub async fn eis(&self) -> Result<OwnedFd> {
        let fd: zbus::zvariant::OwnedFd = self
            .api
            .call("ConnectToEIS", &(&self.path, Options::new()))
            .await?;
        Ok(fd.into())
    }

    pub async fn zones(&self) -> Result<(u32, Vec<super::capture::Zone>)> {
        let mut response = request(
            &self.api,
            "GetZones",
            Some(&self.path),
            Options::new(),
            None,
        )
        .await?;
        Ok((
            response
                .remove("zone_set")
                .ok_or("missing zone set")?
                .try_into()?,
            response
                .remove("zones")
                .ok_or("missing zones")?
                .try_into()?,
        ))
    }

    pub async fn barriers(&self, set: u32, items: &[super::capture::Barrier]) -> Result<()> {
        let rows = items
            .iter()
            .map(|b| {
                Options::from([
                    ("barrier_id", b.id.into()),
                    ("position", Value::from(b.line)),
                ])
            })
            .collect();
        let mut reply = request(
            &self.api,
            "SetPointerBarriers",
            Some(&self.path),
            Options::new(),
            Some((rows, set)),
        )
        .await?;
        if let Some(failed) = reply.remove("failed_barriers") {
            if !Vec::<u32>::try_from(failed)?.is_empty() {
                return Err("desktop refused pointer barriers".into());
            }
        }
        Ok(())
    }

    pub async fn enable(&self, enabled: bool) -> Result<()> {
        Ok(self
            .api
            .call(
                if enabled { "Enable" } else { "Disable" },
                &(&self.path, Options::new()),
            )
            .await?)
    }

    pub async fn release(&self, id: Option<u32>, position: (f64, f64)) -> Result<()> {
        let mut opts = Options::from([("cursor_position", Value::from(position))]);
        if let Some(id) = id {
            opts.insert("activation_id", id.into());
        }
        Ok(self.api.call("Release", &(&self.path, opts)).await?)
    }
}
