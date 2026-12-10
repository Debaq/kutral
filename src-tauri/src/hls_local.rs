// hls_local.rs — pasarela HLS en 127.0.0.1 para mpv.
//
// Los sitios de anime sirven el video desde dominios que algunos operadores
// bloquean en el DNS (Entel en Chile contesta con su propia página para
// nika.playmudos.com y cdn2.ducvomes.com). El scraping ya lo esquiva con DoH
// (net.rs), pero la URL del .m3u8 se le pasaba cruda a mpv, que resuelve con
// el DNS del sistema: la fuente aparecía en la lista y al abrirla no salía
// nada.
//
// Acá mpv habla solo con 127.0.0.1: la pasarela baja la lista y cada segmento
// con el cliente DoH y reescribe la lista para que todo vuelva a pasar por
// ella. Probado contra jkanime desde una red bloqueada (2026-12-09): directo
// falla, por la pasarela reproduce 1080p completo.
//
// No es un proxy abierto: solo escucha en loopback y solo baja URLs que ella
// misma registró (la lista que pidió la app y lo que esa lista nombra).
//
// Es solo para mpv. A la TV (Cast/DLNA) se le sigue mandando la URL original:
// no llega a 127.0.0.1.

use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};
use tiny_http::{Header, Request, Response, Server, StatusCode};

/// Cuánto se recuerda una URL registrada. Un capítulo en pausa de un día para
/// otro deja de responder, igual que vence el token del sitio.
const VIDA: Duration = Duration::from_secs(12 * 3600);

struct Entrada {
    url: String,
    at: Instant,
}

fn registro() -> &'static Mutex<HashMap<String, Entrada>> {
    static R: OnceLock<Mutex<HashMap<String, Entrada>>> = OnceLock::new();
    R.get_or_init(|| Mutex::new(HashMap::new()))
}

/// Puerto de la pasarela; la levanta la primera vez. `None` si no se pudo
/// abrir (ahí mpv recibe la URL original, como antes).
fn puerto() -> Option<u16> {
    static PUERTO: OnceLock<Option<u16>> = OnceLock::new();
    *PUERTO.get_or_init(|| {
        let server = match Server::http("127.0.0.1:0") {
            Ok(s) => s,
            Err(e) => {
                eprintln!("[hls-local] no se pudo abrir: {e}");
                return None;
            }
        };
        let port = server.server_addr().to_ip().map(|a| a.port())?;
        std::thread::spawn(move || {
            for req in server.incoming_requests() {
                // Un hilo por pedido: mpv adelanta segmentos en paralelo.
                std::thread::spawn(move || atender(req, port));
            }
        });
        eprintln!("[hls-local] pasarela HLS en el puerto {port}");
        Some(port)
    })
}

/// Extensión de la URL original, para que mpv/ffmpeg reconozcan el tipo.
fn extension(url: &str) -> String {
    let path = url.split(['?', '#']).next().unwrap_or(url);
    let ultimo = path.rsplit('/').next().unwrap_or("");
    match ultimo.rsplit_once('.') {
        Some((_, ext)) if (1..=5).contains(&ext.len()) && ext.chars().all(|c| c.is_ascii_alphanumeric()) => {
            ext.to_ascii_lowercase()
        }
        _ => "bin".into(),
    }
}

/// Anota `url` y devuelve su dirección local. El id sale del hash: la misma
/// URL siempre da la misma dirección.
fn registrar(url: &str, port: u16) -> String {
    let hash = crate::cache::clave(&["hls", url]);
    let id = &hash[..24];
    registro()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .insert(id.to_string(), Entrada { url: url.to_string(), at: Instant::now() });
    format!("http://127.0.0.1:{port}/{id}.{}", extension(url))
}

fn podar() {
    registro().lock().unwrap_or_else(|e| e.into_inner()).retain(|_, e| e.at.elapsed() < VIDA);
}

/// ¿Es una lista HLS de internet? Lo local (torrent, descargas, la propia
/// pasarela) y lo que no es .m3u8 no se toca.
fn es_hls_remoto(url: &str) -> bool {
    let Ok(u) = url::Url::parse(url) else { return false };
    if !matches!(u.scheme(), "http" | "https") {
        return false;
    }
    if matches!(u.host_str(), None | Some("127.0.0.1") | Some("localhost") | Some("[::1]")) {
        return false;
    }
    u.path().to_ascii_lowercase().ends_with(".m3u8")
}

/// La URL que hay que darle a mpv: la local si `url` es una lista HLS remota,
/// la misma si no.
pub fn para_mpv(url: &str) -> String {
    if !es_hls_remoto(url) {
        return url.to_string();
    }
    let Some(port) = puerto() else { return url.to_string() };
    podar();
    let local = registrar(url, port);
    eprintln!("[hls-local] lista HLS por la pasarela: {local}");
    local
}

/// Reescribe una lista: cada URL (líneas sueltas y `URI="…"` de las etiquetas)
/// pasa a apuntar a la pasarela. Las relativas se resuelven contra `base`.
fn reescribir(texto: &str, base: &str, port: u16) -> String {
    let base = url::Url::parse(base).ok();
    let local = |rel: &str| -> Option<String> {
        if rel.starts_with("data:") {
            return None;
        }
        let abs = base.as_ref()?.join(rel).ok()?;
        matches!(abs.scheme(), "http" | "https").then(|| registrar(abs.as_str(), port))
    };
    let mut out = String::with_capacity(texto.len() * 2);
    for linea in texto.lines() {
        let l = linea.trim();
        if l.is_empty() {
            // nada
        } else if l.starts_with('#') {
            out.push_str(&reescribir_uris(l, &local));
        } else {
            out.push_str(&local(l).unwrap_or_else(|| l.to_string()));
        }
        out.push('\n');
    }
    out
}

/// `#EXT-X-KEY:METHOD=AES-128,URI="clave.key"` → la URI por la pasarela.
fn reescribir_uris(linea: &str, local: &dyn Fn(&str) -> Option<String>) -> String {
    const MARCA: &str = "URI=\"";
    let mut out = String::with_capacity(linea.len());
    let mut resto = linea;
    while let Some(i) = resto.find(MARCA) {
        let ini = i + MARCA.len();
        let Some(largo) = resto[ini..].find('"') else { break };
        let uri = &resto[ini..ini + largo];
        out.push_str(&resto[..ini]);
        out.push_str(&local(uri).unwrap_or_else(|| uri.to_string()));
        resto = &resto[ini + largo..];
    }
    out.push_str(resto);
    out
}

struct Bajado {
    status: u16,
    tipo: String,
    rango: Option<String>,
    /// Tras redirecciones: las URLs relativas de la lista cuelgan de acá.
    url_final: String,
    cuerpo: Vec<u8>,
}

async fn bajar(url: &str, rango: Option<&str>) -> Result<Bajado, String> {
    let mut req = crate::net::media_client()?.get(url);
    if let Some(r) = rango {
        req = req.header("Range", r);
    }
    let resp = req.send().await.map_err(|e| format!("GET: {e}"))?;
    let cab = |n: &str| resp.headers().get(n).and_then(|v| v.to_str().ok()).map(str::to_string);
    let status = resp.status().as_u16();
    let tipo = cab("content-type").unwrap_or_else(|| "application/octet-stream".into());
    let rango = cab("content-range");
    let url_final = resp.url().to_string();
    let cuerpo = resp.bytes().await.map_err(|e| format!("cuerpo: {e}"))?.to_vec();
    Ok(Bajado { status, tipo, rango, url_final, cuerpo })
}

fn cabecera(k: &str, v: &str) -> Option<Header> {
    Header::from_bytes(k.as_bytes(), v.as_bytes()).ok()
}

fn atender(req: Request, port: u16) {
    let id = req
        .url()
        .split('?')
        .next()
        .unwrap_or("")
        .trim_start_matches('/')
        .split('.')
        .next()
        .unwrap_or("")
        .to_string();
    let destino = registro()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get(&id)
        .filter(|e| e.at.elapsed() < VIDA)
        .map(|e| e.url.clone());
    let Some(destino) = destino else {
        let _ = req.respond(Response::empty(StatusCode(404)));
        return;
    };
    let rango = req
        .headers()
        .iter()
        .find(|h| h.field.equiv("Range"))
        .map(|h| h.value.as_str().to_string());
    let b = match tauri::async_runtime::block_on(bajar(&destino, rango.as_deref())) {
        Ok(b) => b,
        Err(e) => {
            eprintln!("[hls-local] {id} falló: {e}");
            let _ = req.respond(Response::empty(StatusCode(502)));
            return;
        }
    };
    let (cuerpo, tipo) = if b.cuerpo.starts_with(b"#EXTM3U") {
        let lista = reescribir(&String::from_utf8_lossy(&b.cuerpo), &b.url_final, port);
        (lista.into_bytes(), "application/vnd.apple.mpegurl".to_string())
    } else {
        (b.cuerpo, b.tipo)
    };
    let mut resp = Response::from_data(cuerpo).with_status_code(StatusCode(b.status));
    if let Some(h) = cabecera("Content-Type", &tipo) {
        resp.add_header(h);
    }
    if let Some(h) = b.rango.as_deref().and_then(|r| cabecera("Content-Range", r)) {
        resp.add_header(h);
    }
    let _ = req.respond(resp);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn solo_listas_hls_remotas() {
        assert!(es_hls_remoto("https://nika.tld/abc.m3u8?st=x&e=1"));
        assert!(es_hls_remoto("http://cdn.tld/a/b/INDEX.M3U8"));
        assert!(!es_hls_remoto("http://127.0.0.1:41234/stream/0"));
        assert!(!es_hls_remoto("http://127.0.0.1:5000/abc.m3u8"));
        assert!(!es_hls_remoto("http://localhost:5000/abc.m3u8"));
        assert!(!es_hls_remoto("https://rd.tld/d/peli.mkv"));
        assert!(!es_hls_remoto("/home/u/video.m3u8"));
    }

    #[test]
    fn extension_de_la_url() {
        assert_eq!(extension("https://a.tld/x/00v2x.ts"), "ts");
        assert_eq!(extension("https://a.tld/x/lista.M3U8?st=1.2"), "m3u8");
        assert_eq!(extension("https://a.tld/x/sin-extension"), "bin");
        assert_eq!(extension("https://a.tld/x.y/segmento"), "bin");
    }

    #[test]
    fn la_lista_queda_toda_por_la_pasarela() {
        let lista = "#EXTM3U\n#EXT-X-VERSION:3\n#EXT-X-KEY:METHOD=AES-128,URI=\"k/clave.key\",IV=0x1\n\
                     #EXTINF:4.5,\nhttps://cdn2.tld/segs/00.ts\n#EXTINF:4.5,\nsegs/01.ts?t=9\n#EXT-X-ENDLIST\n";
        let r = reescribir(lista, "https://nika.tld/v/abc.m3u8?st=1", 5555);
        let lineas: Vec<&str> = r.lines().collect();
        assert_eq!(lineas[0], "#EXTM3U");
        assert_eq!(lineas[1], "#EXT-X-VERSION:3");
        assert!(lineas[2].starts_with("#EXT-X-KEY:METHOD=AES-128,URI=\"http://127.0.0.1:5555/"));
        assert!(lineas[2].ends_with(".key\",IV=0x1"));
        assert!(lineas[4].starts_with("http://127.0.0.1:5555/") && lineas[4].ends_with(".ts"));
        assert!(lineas[6].starts_with("http://127.0.0.1:5555/") && lineas[6].ends_with(".ts"));
        assert_eq!(lineas[7], "#EXT-X-ENDLIST");
        assert!(!r.contains("cdn2.tld") && !r.contains("segs/"));

        // Lo registrado es la URL absoluta: la relativa cuelga de la lista.
        let id = lineas[6].rsplit('/').next().unwrap().split('.').next().unwrap();
        let reg = registro().lock().unwrap();
        assert_eq!(reg.get(id).map(|e| e.url.as_str()), Some("https://nika.tld/v/segs/01.ts?t=9"));
    }
}
