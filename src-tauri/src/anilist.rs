// AniList — fuente de conocimiento para el tab Anime (reemplaza a TMDb ahí).
//
// - Catálogo/búsqueda: GraphQL público de AniList (sin key, 90 req/min).
// - Metadata de episodios + mapeo de IDs (MAL/Kitsu/AniDB/IMDb): ani.zip,
//   una sola llamada por anime, cacheada en memoria.
//
// Patrón tomado de Otaku (plugin.video.otaku): un ID maestro (acá AniList),
// tabla de mappings para traducir a los IDs que entienden los scrapers
// (kitsu → Torrentio, imdb → resto), y un indexer aparte (ani.zip) para
// títulos/thumbnails de episodios porque AniList no los tiene.
//
// Las respuestas se adaptan al MISMO shape que los comandos TMDb
// (TmdbListResp/TmdbItem/EpisodeMini) para que el frontend cambie lo mínimo.
// Diferencia: poster_path/still_path llevan URL COMPLETA (https://…), no
// fragmento TMDb — el frontend detecta el prefijo http.

use crate::{EpisodeMini, PersonMini, SeasonMini, TmdbItem, TmdbListResp};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

const GRAPHQL_URL: &str = "https://graphql.anilist.co";
const ANIZIP_BASE: &str = "https://api.ani.zip/mappings?";
const ANIZIP_TTL_H: u64 = 12;
const PER_PAGE: u32 = 20;

fn http() -> Result<reqwest::Client, String> {
    reqwest::Client::builder()
        .user_agent("kutral/0.1")
        .timeout(Duration::from_secs(12))
        .build()
        .map_err(|e| format!("client: {e}"))
}

// ========================================================================
// Salud de AniList  →  respaldo Kitsu
// ========================================================================
//
// AniList apaga su API entera cada tanto (403 "temporarily disabled"). Cuando
// pasa, TODA la pestaña anime se cae. En vez de reintentar contra un servicio
// muerto en cada scroll, marcamos la fuente como caída y servimos desde Kitsu
// (ver `kitsu.rs`), reintentando AniList cada ANILIST_RETRY_MIN minutos para
// volver solos cuando reviva.

const ANILIST_RETRY_MIN: u64 = 10;

/// `Some(t)` = no reintentar AniList hasta `t`. `None` = fuente sana.
fn anilist_gate() -> &'static Mutex<Option<Instant>> {
    static GATE: OnceLock<Mutex<Option<Instant>>> = OnceLock::new();
    GATE.get_or_init(|| Mutex::new(None))
}

fn anilist_is_down() -> bool {
    let mut g = anilist_gate().lock().unwrap_or_else(|e| e.into_inner());
    match *g {
        Some(until) if Instant::now() < until => true,
        Some(_) => {
            // Venció la espera: dejamos pasar un intento de sondeo.
            *g = None;
            false
        }
        None => false,
    }
}

fn mark_anilist_down(why: &str) {
    let mut g = anilist_gate().lock().unwrap_or_else(|e| e.into_inner());
    if g.is_none() {
        eprintln!("[anilist] caída ({why}) → respaldo Kitsu por {ANILIST_RETRY_MIN} min");
    }
    *g = Some(Instant::now() + Duration::from_secs(ANILIST_RETRY_MIN * 60));
}

/// Límite de peticiones (429): AniList está sana, solo pide esperar. Se pausa
/// lo que ella diga (≈1 min) en vez de los 10 min de una caída real — antes un
/// solo 429 dejaba toda la pestaña sin fichas durante 10 minutos.
fn mark_anilist_limitada(espera: Duration) {
    let mut g = anilist_gate().lock().unwrap_or_else(|e| e.into_inner());
    if g.is_none() {
        eprintln!("[anilist] límite de peticiones → pausa de {} s", espera.as_secs());
    }
    *g = Some(Instant::now() + espera);
}

fn mark_anilist_up() {
    let mut g = anilist_gate().lock().unwrap_or_else(|e| e.into_inner());
    if g.is_some() {
        eprintln!("[anilist] revivió → vuelve a ser la fuente principal");
    }
    *g = None;
}

// ========================================================================
// GraphQL plumbing
// ========================================================================

struct GqlError {
    msg: String,
    /// `Some` = límite de peticiones (429): cuánto pide esperar AniList.
    espera: Option<Duration>,
}

impl GqlError {
    fn caida(msg: String) -> Self {
        Self { msg, espera: None }
    }
}

/// Tres salidas, y no significan lo mismo:
/// - red caída, 5xx o `errors` en el cuerpo (así viaja el 403 de "API
///   temporarily disabled") → AniList no está sirviendo: respaldo 10 min.
/// - 429 → AniList está sana pero pide esperar (30 peticiones/min): pausa
///   corta, la que diga `Retry-After`.
/// - 404 "Not Found" NO es error: es un media que no existe. Sale como `Ok`
///   con `Media: null` y lo distingue quien llama. (Antes un solo id borrado
///   marcaba toda AniList como caída.)
///
/// Con la compuerta cerrada no se manda nada: insistir durante un 429 solo
/// alarga el castigo.
async fn gql(query: &str, variables: serde_json::Value) -> Result<serde_json::Value, String> {
    if anilist_is_down() {
        return Err("anilist en pausa".into());
    }
    match gql_inner(query, variables).await {
        Ok(v) => {
            mark_anilist_up();
            Ok(v)
        }
        Err(e) => {
            match e.espera {
                Some(d) => mark_anilist_limitada(d),
                None => mark_anilist_down(&e.msg),
            }
            Err(e.msg)
        }
    }
}

async fn gql_inner(
    query: &str,
    variables: serde_json::Value,
) -> Result<serde_json::Value, GqlError> {
    let body = serde_json::json!({ "query": query, "variables": variables });
    let resp = http()
        .map_err(GqlError::caida)?
        .post(GRAPHQL_URL)
        .json(&body)
        .send()
        .await
        .map_err(|e| GqlError::caida(format!("anilist red: {e}")))?;
    let status = resp.status();
    if status == reqwest::StatusCode::TOO_MANY_REQUESTS {
        let seg = resp
            .headers()
            .get("retry-after")
            .and_then(|h| h.to_str().ok())
            .and_then(|t| t.trim().parse::<u64>().ok())
            .unwrap_or(60)
            .clamp(5, 120);
        return Err(GqlError {
            msg: "anilist 429 (límite de peticiones)".into(),
            espera: Some(Duration::from_secs(seg)),
        });
    }
    let v: serde_json::Value = resp
        .json()
        .await
        .map_err(|e| GqlError::caida(format!("anilist parse: {e}")))?;
    if status == reqwest::StatusCode::NOT_FOUND {
        return Ok(v["data"].clone());
    }
    if let Some(errs) = v.get("errors").filter(|e| !e.is_null()) {
        return Err(GqlError::caida(format!("anilist gql: {errs}")));
    }
    if !status.is_success() {
        return Err(GqlError::caida(format!("anilist {status}")));
    }
    Ok(v["data"].clone())
}

pub(crate) fn s(v: &serde_json::Value) -> Option<String> {
    v.as_str().filter(|x| !x.is_empty()).map(|x| x.to_string())
}

/// AniList manda descripciones con HTML liviano (<br>, <i>…). Lo limpiamos.
pub(crate) fn strip_html(t: &str) -> String {
    let t = t.replace("<br>", "\n").replace("<br/>", "\n").replace("<br />", "\n");
    let mut out = String::with_capacity(t.len());
    let mut in_tag = false;
    for c in t.chars() {
        match c {
            '<' => in_tag = true,
            '>' => in_tag = false,
            _ if !in_tag => out.push(c),
            _ => {}
        }
    }
    out.trim().to_string()
}

fn media_title(m: &serde_json::Value) -> String {
    s(&m["title"]["english"])
        .or_else(|| s(&m["title"]["romaji"]))
        .unwrap_or_default()
}

fn media_to_item(m: &serde_json::Value) -> TmdbItem {
    let date = m["startDate"]["year"].as_u64().map(|y| {
        let mo = m["startDate"]["month"].as_u64().unwrap_or(1);
        let d = m["startDate"]["day"].as_u64().unwrap_or(1);
        format!("{y:04}-{mo:02}-{d:02}")
    });
    TmdbItem {
        id: m["id"].as_u64().unwrap_or(0),
        title: None,
        name: Some(media_title(m)),
        poster_path: s(&m["coverImage"]["extraLarge"]).or_else(|| s(&m["coverImage"]["large"])),
        overview: s(&m["description"]).map(|d| strip_html(&d)).unwrap_or_default(),
        vote_average: m["averageScore"].as_f64().map(|x| x / 10.0).unwrap_or(0.0) as f32,
        release_date: None,
        first_air_date: date,
        // Vera no consume estas fuentes (solo TMDb); campos neutros.
        genre_ids: Vec::new(),
        vote_count: None,
        popularity: None,
        original_language: None,
    }
}

// ========================================================================
// Comando: catálogo / búsqueda
// ========================================================================

/// Catálogo anime vía AniList. `sort` es un MediaSort de AniList
/// (POPULARITY_DESC, SCORE_DESC, TRENDING_DESC, START_DATE_DESC, …).
/// `genres` es CSV de géneros AniList en inglés ("Action,Romance").
/// Con `search`, AniList ordena por relevancia y se ignora `sort`.
/// `season` (WINTER/SPRING/SUMMER/FALL) + `season_year` filtran por cour;
/// solo aplican si vienen ambos.
#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn anilist_discover(
    app: tauri::AppHandle,
    page: u32,
    sort: Option<String>,
    genres: Option<String>,
    search: Option<String>,
    season: Option<String>,
    season_year: Option<u32>,
    ninos: Option<bool>,
) -> Result<TmdbListResp, String> {
    let ninos = ninos.unwrap_or(false);
    // Caché en disco de la página, igual que el discover de TMDb. La búsqueda
    // queda afuera: cada tecla es una consulta distinta y llenaría el disco de
    // páginas que nadie vuelve a pedir.
    let buscando = search.as_deref().map(|s| !s.trim().is_empty()).unwrap_or(false);
    let clave = crate::cache::clave(&[
        "anilist",
        &page.to_string(),
        sort.as_deref().unwrap_or(""),
        genres.as_deref().unwrap_or(""),
        season.as_deref().unwrap_or(""),
        &season_year.map(|y| y.to_string()).unwrap_or_default(),
        if ninos { "ninos" } else { "" },
    ]);
    if !buscando {
        if let Some(json) = crate::cache::lista_get(&app, &clave) {
            if let Ok(r) = serde_json::from_str::<TmdbListResp>(&json) {
                return Ok(r);
            }
        }
    }

    // Ruta normal. Si AniList está caída (o se cae en este intento), el
    // catálogo lo sirve Kitsu con el MISMO vocabulario de entrada.
    let mut resp: Option<TmdbListResp> = None;
    if !anilist_is_down() {
        match discover_anilist(page, sort.clone(), genres.clone(), search.clone(), season.clone(), season_year, ninos)
            .await
        {
            Ok(r) => resp = Some(r),
            Err(e) => eprintln!("[anilist] discover falló: {e}"),
        }
    }
    let de_anilist = resp.is_some();
    let resp = match resp {
        Some(r) => r,
        None => crate::kitsu::discover(page, sort, genres, search, season, season_year, ninos)
            .await
            .map_err(|e| format!("El catálogo de anime no está disponible ahora mismo. ({e})"))?,
    };
    // Vacío no se cachea: suele ser AniList/Kitsu fallando, no un catálogo
    // realmente vacío, y quedaría clavado 12 horas.
    // Lo del respaldo tampoco: una página de Kitsu guardada quedaba mezclada
    // horas entre las de AniList (otro orden, otros ids → títulos repetidos o
    // que faltan) aunque AniList hubiera vuelto al minuto.
    if de_anilist && !buscando && !resp.results.is_empty() {
        if let Ok(json) = serde_json::to_string(&resp) {
            crate::cache::lista_put(&app, &clave, &json);
        }
    }
    Ok(resp)
}

const GENEROS_NO_NINOS: [&str; 5] = ["Ecchi", "Hentai", "Horror", "Psychological", "Thriller"];

async fn discover_anilist(
    page: u32,
    sort: Option<String>,
    genres: Option<String>,
    search: Option<String>,
    season: Option<String>,
    season_year: Option<u32>,
    ninos: bool,
) -> Result<TmdbListResp, String> {
    let search = search.filter(|q| !q.trim().is_empty());
    let genre_list: Vec<String> = genres
        .unwrap_or_default()
        .split(',')
        .map(|g| g.trim().to_string())
        .filter(|g| !g.is_empty())
        .collect();

    // Args dinámicos: AniList trata `search: null` como filtro real, así que
    // los campos opcionales solo entran a la query cuando hay valor.
    let mut defs = String::from("$page: Int, $perPage: Int");
    let mut args = String::from("type: ANIME, isAdult: false");
    let mut vars = serde_json::json!({ "page": page, "perPage": PER_PAGE });
    if let Some(q) = &search {
        defs.push_str(", $search: String");
        args.push_str(", search: $search, sort: SEARCH_MATCH");
        vars["search"] = serde_json::json!(q.trim());
    } else {
        defs.push_str(", $sort: [MediaSort]");
        args.push_str(", sort: $sort");
        vars["sort"] = serde_json::json!([sort.unwrap_or_else(|| "POPULARITY_DESC".into())]);
    }
    if !genre_list.is_empty() {
        defs.push_str(", $genres: [String]");
        args.push_str(", genre_in: $genres");
        vars["genres"] = serde_json::json!(genre_list);
    }
    // Perfil de niños: AniList no tiene clasificación por edad; se sacan los
    // géneros que no son para niños.
    if ninos {
        defs.push_str(", $sinGeneros: [String]");
        args.push_str(", genre_not_in: $sinGeneros");
        vars["sinGeneros"] = serde_json::json!(GENEROS_NO_NINOS);
    }
    if let (Some(se), Some(sy)) = (season.filter(|s| !s.trim().is_empty()), season_year) {
        defs.push_str(", $season: MediaSeason, $seasonYear: Int");
        args.push_str(", season: $season, seasonYear: $seasonYear");
        vars["season"] = serde_json::json!(se.trim());
        vars["seasonYear"] = serde_json::json!(sy);
    }

    let query = format!(
        "query ({defs}) {{
          Page(page: $page, perPage: $perPage) {{
            pageInfo {{ currentPage lastPage hasNextPage }}
            media({args}) {{
              id
              title {{ romaji english }}
              coverImage {{ extraLarge large }}
              description
              averageScore
              startDate {{ year month day }}
            }}
          }}
        }}"
    );

    let data = gql(&query, vars).await?;
    let pg = &data["Page"];
    let results: Vec<TmdbItem> = pg["media"]
        .as_array()
        .map(|a| a.iter().map(media_to_item).filter(|i| i.id > 0).collect())
        .unwrap_or_default();
    Ok(TmdbListResp {
        page: pg["pageInfo"]["currentPage"].as_u64().unwrap_or(page as u64),
        total_pages: pg["pageInfo"]["lastPage"].as_u64().unwrap_or(page as u64),
        results,
    })
}

// ========================================================================
// Personajes — caritas para los perfiles
// ========================================================================

#[derive(Serialize)]
pub struct Personaje {
    nombre: String,
    imagen: String,
    /// El anime más popular en que sale, para distinguir a los tocayos.
    de: String,
}

/// Personajes para la carita de un perfil: los más queridos de AniList, o los
/// que calzan con `buscar`. Los que no tienen imagen propia (AniList pone un
/// muñeco gris) quedan fuera.
#[tauri::command]
pub async fn anilist_personajes(buscar: Option<String>) -> Result<Vec<Personaje>, String> {
    let buscar = buscar.map(|q| q.trim().to_string()).filter(|q| !q.is_empty());
    // Como en discover: `search: null` filtra de verdad, así que solo entra con texto.
    let (defs, args, vars) = match &buscar {
        Some(q) => ("($q: String)", "search: $q, sort: SEARCH_MATCH", serde_json::json!({ "q": q })),
        None => ("", "sort: FAVOURITES_DESC", serde_json::json!({})),
    };
    let query = format!(
        "query {defs} {{
          Page(perPage: 40) {{
            characters({args}) {{
              name {{ full }}
              image {{ large }}
              media(perPage: 1, sort: POPULARITY_DESC, type: ANIME) {{
                nodes {{ title {{ romaji english }} }}
              }}
            }}
          }}
        }}"
    );
    let data = gql(&query, vars).await?;
    let lista = data["Page"]["characters"].as_array().cloned().unwrap_or_default();
    Ok(lista
        .iter()
        .filter_map(|c| {
            let imagen = s(&c["image"]["large"]).filter(|u| !u.ends_with("/default.jpg"))?;
            let t = &c["media"]["nodes"][0]["title"];
            Some(Personaje {
                nombre: s(&c["name"]["full"]).unwrap_or_default(),
                imagen,
                de: s(&t["english"]).or_else(|| s(&t["romaji"])).unwrap_or_default(),
            })
        })
        .collect())
}

// ========================================================================
// ani.zip — episodios + mapeo de IDs (cacheado)
// ========================================================================

struct AnizipEntry {
    at: Instant,
    data: serde_json::Value,
}

/// Caché indexado por `(parámetro, id)`. La clave lleva el nombre del parámetro
/// porque ani.zip se consulta por `anilist_id` (ruta normal) y por `kitsu_id`
/// (ruta de respaldo, ver `kitsu.rs`): son espacios de ids distintos y con una
/// clave solo numérica el anime 21 de AniList pisaría al 21 de Kitsu.
fn anizip_cache() -> &'static Mutex<HashMap<(&'static str, u64), AnizipEntry>> {
    static CACHE: OnceLock<Mutex<HashMap<(&'static str, u64), AnizipEntry>>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

/// Trae el mapping de ani.zip por el parámetro indicado ("anilist_id"/"kitsu_id").
pub(crate) async fn anizip_fetch_by(
    param: &'static str,
    id: u64,
) -> Result<serde_json::Value, String> {
    let ttl = Duration::from_secs(ANIZIP_TTL_H * 3600);
    if let Some(e) = anizip_cache().lock().unwrap_or_else(|e| e.into_inner()).get(&(param, id)) {
        if e.at.elapsed() < ttl {
            return Ok(e.data.clone());
        }
    }
    let recordar = |at: Instant, v: &serde_json::Value| {
        anizip_cache()
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert((param, id), AnizipEntry { at, data: v.clone() });
    };
    // Disco: sobrevive al cierre de la app. De acá salen los ids cruzados
    // (kitsu/imdb) que habilitan "Descubrir", así que perderlos = título que
    // no se puede abrir.
    let clave = format!("{param}:{id}");
    let en_disco = crate::cache::anime_get("anizip", &clave).and_then(|(json, edad)| {
        let v = serde_json::from_str::<serde_json::Value>(&json).ok()?;
        Some((v, Duration::from_millis(edad as u64)))
    });
    if let Some((v, edad)) = &en_disco {
        if *edad < ttl {
            recordar(Instant::now().checked_sub(*edad).unwrap_or_else(Instant::now), v);
            return Ok(v.clone());
        }
    }
    match anizip_bajar(&format!("{ANIZIP_BASE}{param}={id}")).await {
        Ok(v) => {
            recordar(Instant::now(), &v);
            crate::cache::anime_put("anizip", &clave, &v.to_string());
            Ok(v)
        }
        // La red falló: lo guardado sirve aunque esté vencido.
        Err(e) => match en_disco {
            Some((v, _)) => {
                eprintln!("[anizip] {clave} falló ({e}) → se usa lo guardado");
                Ok(v)
            }
            None => Err(e),
        },
    }
}

async fn anizip_bajar(url: &str) -> Result<serde_json::Value, String> {
    let resp = http()?.get(url).send().await.map_err(|e| format!("anizip red: {e}"))?;
    if !resp.status().is_success() {
        return Err(format!("anizip {}", resp.status()));
    }
    resp.json().await.map_err(|e| format!("anizip parse: {e}"))
}

async fn anizip_fetch(anilist_id: u64) -> Result<serde_json::Value, String> {
    anizip_fetch_by("anilist_id", anilist_id).await
}

/// Episodios a partir de un mapping de ani.zip ya bajado. Compartido con la
/// ruta Kitsu, que trae el mismo JSON por otra clave.
pub(crate) fn anizip_to_episodes(data: &serde_json::Value) -> Vec<EpisodeMini> {
    let eps = data["episodes"].as_object().cloned().unwrap_or_default();
    let mut out: Vec<EpisodeMini> = Vec::with_capacity(eps.len());
    for (key, e) in eps {
        // Las keys son "1","2"… para regulares y "S1"… para specials.
        let Ok(n) = key.parse::<u32>() else { continue };
        let name = s(&e["title"]["en"])
            .or_else(|| s(&e["title"]["x-jat"]))
            .or_else(|| s(&e["title"]["ja"]))
            .unwrap_or_else(|| format!("Episodio {n}"));
        out.push(EpisodeMini {
            episode_number: n,
            name,
            overview: s(&e["overview"]).map(|o| strip_html(&o)).unwrap_or_default(),
            still_path: s(&e["image"]),
            air_date: s(&e["airDate"]).or_else(|| s(&e["airdate"])),
            runtime: e["runtime"].as_u64().or_else(|| e["length"].as_u64()).map(|x| x as u32),
        });
    }
    out.sort_by_key(|e| e.episode_number);
    out
}

/// IDs cruzados que entienden los scrapers (kitsu → Torrentio, imdb → resto).
#[derive(Debug, Default, Clone, Serialize)]
pub struct AnimeIds {
    pub mal_id: Option<u64>,
    pub kitsu_id: Option<u64>,
    pub anidb_id: Option<u64>,
    pub imdb_id: Option<String>,
    /// Ficha equivalente en TMDb. Ni AniList ni Kitsu tienen sinopsis en
    /// español, así que de acá sale la traducción (ver `crate::tmdb_overview_es`).
    pub tmdb_id: Option<u64>,
    /// "TV" o "MOVIE" según ani.zip: decide el endpoint TMDb a consultar.
    pub tmdb_type: Option<String>,
}

pub(crate) fn id_num(v: &serde_json::Value) -> Option<u64> {
    v.as_u64().or_else(|| v.as_str().and_then(|x| x.parse().ok()))
}

pub(crate) fn extract_ids(anizip: &serde_json::Value) -> AnimeIds {
    let m = &anizip["mappings"];
    AnimeIds {
        mal_id: id_num(&m["mal_id"]),
        kitsu_id: id_num(&m["kitsu_id"]),
        anidb_id: id_num(&m["anidb_id"]),
        imdb_id: s(&m["imdb_id"]).filter(|i| i.starts_with("tt")),
        tmdb_id: id_num(&m["themoviedb_id"]),
        tmdb_type: s(&m["type"]),
    }
}

// ========================================================================
// Comando: qué ver después de terminar un anime
// ========================================================================

/// Secuela (o continuación directa) primero, después las recomendaciones de la
/// comunidad. Es lo que alimenta la pantalla de fin: al terminar la temporada 1
/// lo que se quiere ofrecer es la temporada 2, no "otro anime parecido".
///
/// Devuelve el mismo shape que el catálogo (TmdbListResp) para que la pantalla
/// de fin trate igual a anime, series y películas.
#[tauri::command]
pub async fn anilist_relacionados(id: u64) -> Result<TmdbListResp, String> {
    // Id del catálogo de respaldo: lo atiende Kitsu de punta a punta.
    if let Some(kid) = crate::kitsu::split_id(id) {
        return crate::kitsu::relacionados(kid).await;
    }
    // AniList caída: el anime es suyo, pero ani.zip sabe su equivalente en
    // Kitsu y desde ahí se arma la misma lista (secuela + parecidos).
    if anilist_is_down() {
        return por_kitsu(id).await;
    }
    const CAMPOS: &str = "id type isAdult
      title { romaji english }
      coverImage { extraLarge large }
      description
      averageScore
      startDate { year month day }";
    let query = format!(
        "query ($id: Int) {{
          Media(id: $id, type: ANIME) {{
            relations {{ edges {{ relationType(version: 2) node {{ {CAMPOS} }} }} }}
            recommendations(sort: RATING_DESC, perPage: 12) {{
              nodes {{ mediaRecommendation {{ {CAMPOS} }} }}
            }}
          }}
        }}"
    );
    // Si AniList se cae JUSTO acá (es lo normal: la marca como caída este
    // mismo intento), la lista igual sale por Kitsu.
    let data = match gql(&query, serde_json::json!({ "id": id })).await {
        Ok(d) => d,
        Err(e) => {
            eprintln!("[anilist] relacionados falló: {e}");
            return por_kitsu(id).await;
        }
    };
    let m = &data["Media"];

    let mut results: Vec<TmdbItem> = Vec::new();
    let mut vistos: Vec<u64> = vec![id];
    let push = |nodo: &serde_json::Value, results: &mut Vec<TmdbItem>, vistos: &mut Vec<u64>| {
        // Solo anime reproducible por la ruta normal: nada de manga ni +18.
        if s(&nodo["type"]).as_deref() != Some("ANIME") || nodo["isAdult"].as_bool() == Some(true) {
            return;
        }
        let it = media_to_item(nodo);
        if it.id == 0 || vistos.contains(&it.id) {
            return;
        }
        vistos.push(it.id);
        results.push(it);
    };

    // SEQUEL = la continuación. El resto de relaciones (precuelas, adaptaciones,
    // spin-offs) no son "lo que sigue" y quedan fuera a propósito.
    if let Some(edges) = m["relations"]["edges"].as_array() {
        for e in edges.iter().filter(|e| s(&e["relationType"]).as_deref() == Some("SEQUEL")) {
            push(&e["node"], &mut results, &mut vistos);
        }
    }
    if let Some(nodes) = m["recommendations"]["nodes"].as_array() {
        for n in nodes {
            push(&n["mediaRecommendation"], &mut results, &mut vistos);
        }
    }
    Ok(TmdbListResp { page: 1, total_pages: 1, results })
}

/// Respaldo por Kitsu para un id de AniList: ani.zip traduce el id y Kitsu pone
/// la secuela y los parecidos. Sin traducción no hay nada que ofrecer, y una
/// lista vacía es mejor que un error al terminar un capítulo.
async fn por_kitsu(anilist_id: u64) -> Result<TmdbListResp, String> {
    let vacia = TmdbListResp { page: 1, total_pages: 1, results: Vec::new() };
    let Ok(z) = anizip_fetch(anilist_id).await else { return Ok(vacia) };
    let Some(kid) = extract_ids(&z).kitsu_id else { return Ok(vacia) };
    Ok(crate::kitsu::relacionados(kid).await.unwrap_or(vacia))
}

/// Lista de episodios para el EpisodePicker (mismo shape que tmdb_season).
/// still_path lleva URL completa. Solo episodios regulares (sin specials).
///
/// El `id` puede venir del catálogo AniList o del de respaldo Kitsu; el rango
/// lo dice (ver `kitsu::is_kitsu_id`). El nombre del parámetro sigue siendo
/// `anilistId` para no tocar las llamadas del frontend.
#[tauri::command]
pub async fn anizip_episodes(anilist_id: u64) -> Result<Vec<EpisodeMini>, String> {
    if let Some(kid) = crate::kitsu::split_id(anilist_id) {
        return crate::kitsu::episodes(kid).await;
    }
    let data = anizip_fetch(anilist_id).await?;
    Ok(anizip_to_episodes(&data))
}

// ========================================================================
// Comando: detalle (shape compatible con tmdb_detail + IDs anime)
// ========================================================================

#[derive(Serialize, Deserialize, Clone)]
pub struct AnimeDetail {
    pub id: u64,
    pub media_type: String, // "tv" (o "movie" si format MOVIE → fuentes directo)
    pub title: String,
    pub overview: String,
    pub poster_path: Option<String>,
    pub backdrop_path: Option<String>,
    pub vote_average: f32,
    pub year: String,
    pub imdb_id: Option<String>,
    pub runtime: Option<u32>,
    pub genres: Vec<String>,
    pub directors: Vec<PersonMini>,
    pub cast: Vec<PersonMini>,
    pub images: Vec<String>,
    pub number_of_seasons: Option<u32>,
    pub seasons: Vec<SeasonMini>,
    pub status: Option<String>,
    pub original_title: Option<String>,
    // --- extras anime (no existen en TMDb) ---
    pub is_anime: bool,
    pub mal_id: Option<u64>,
    pub kitsu_id: Option<u64>,
    pub anidb_id: Option<u64>,
    pub trailer_youtube: Option<String>,
    pub format: Option<String>,
}

/// El `id` puede ser de AniList o de Kitsu: el rango lo dice. Así un listado
/// servido por el respaldo sigue funcionando aunque AniList reviva entremedio
/// (si no, el id de Kitsu se consultaría contra AniList y traería otro anime).
#[tauri::command]
///
/// `api_key` (TMDb) es opcional y solo se usa para traer la sinopsis en
/// español: sin ella el detalle funciona igual, con el texto en inglés.
pub async fn anilist_detail(id: u64, api_key: Option<String>) -> Result<AnimeDetail, String> {
    let key = api_key.unwrap_or_default();
    if let Some(kid) = crate::kitsu::split_id(id) {
        return crate::kitsu::detail(kid, &key).await;
    }
    // Ficha ya armada: volver a pasar por una card no gasta peticiones. Con
    // 30 por minuto de tope, recorrer el catálogo las agotaba en segundos.
    let clave = (id, !key.is_empty());
    if let Some(d) = detalle_cache_get(clave) {
        return Ok(d);
    }
    // Disco: la ficha ya vista en otra sesión. Fresca → ni se toca la red.
    let en_disco = detalle_disco_get(clave);
    if let Some((g, edad)) = &en_disco {
        if *edad < g.vigencia() {
            detalle_cache_put(clave, &g.d);
            return Ok(g.d.clone());
        }
    }
    if !anilist_is_down() {
        match detail_anilist(id, &key).await {
            Ok((d, completo, terminado)) => {
                // Sin ani.zip la ficha sale sin ids cruzados: no se guarda,
                // así el próximo intento puede traerlos.
                if completo {
                    detalle_cache_put(clave, &d);
                    detalle_disco_put(clave, &d, terminado);
                }
                return Ok(d);
            }
            Err(e) => eprintln!("[anilist] detalle {id} falló: {e}"),
        }
    }
    // AniList en pausa o caída. Primero la ficha guardada aunque esté vencida
    // (es la completa: reparto, temporada); si nunca se vio, sale por Kitsu.
    // Antes acá se devolvía un error y TODO el anime quedaba sin poder abrirse
    // mientras durara la pausa.
    if let Some((g, _)) = en_disco {
        return Ok(g.d);
    }
    detalle_por_kitsu(id, &key).await
}

/// Lo que se guarda en disco por ficha. `terminado` decide cuánto dura: un
/// anime que ya acabó casi no cambia; uno en emisión suma capítulos.
#[derive(Serialize, Deserialize)]
struct DetalleGuardado {
    terminado: bool,
    d: AnimeDetail,
}

impl DetalleGuardado {
    fn vigencia(&self) -> Duration {
        let horas = if self.terminado { 30 * 24 } else { 12 };
        Duration::from_secs(horas * 3600)
    }
}

fn clave_disco((id, es): ClaveDetalle) -> String {
    format!("{id}:{}", if es { "es" } else { "orig" })
}

fn detalle_disco_get(clave: ClaveDetalle) -> Option<(DetalleGuardado, Duration)> {
    let (json, edad) = crate::cache::anime_get("detalle", &clave_disco(clave))?;
    let g = serde_json::from_str::<DetalleGuardado>(&json).ok()?;
    Some((g, Duration::from_millis(edad as u64)))
}

fn detalle_disco_put(clave: ClaveDetalle, d: &AnimeDetail, terminado: bool) {
    let g = DetalleGuardado { terminado, d: d.clone() };
    if let Ok(json) = serde_json::to_string(&g) {
        crate::cache::anime_put("detalle", &clave_disco(clave), &json);
    }
}

/// Respaldo del detalle para un id de AniList: ani.zip lo traduce a Kitsu.
/// La ficha conserva el id de AniList — es el que tiene la card, el historial
/// y el que `anizip_episodes` sabe resolver.
async fn detalle_por_kitsu(anilist_id: u64, api_key: &str) -> Result<AnimeDetail, String> {
    const SIN: &str = "No se pudo cargar la ficha de este anime. Prueba de nuevo en un momento.";
    let z = anizip_fetch(anilist_id).await.map_err(|e| format!("{SIN} ({e})"))?;
    let kid = extract_ids(&z).kitsu_id.ok_or_else(|| SIN.to_string())?;
    let mut d = crate::kitsu::detail(kid, api_key).await.map_err(|e| format!("{SIN} ({e})"))?;
    d.id = anilist_id;
    Ok(d)
}

const DETALLE_TTL_MIN: u64 = 60;

type ClaveDetalle = (u64, bool);

fn detalle_cache() -> &'static Mutex<HashMap<ClaveDetalle, (Instant, AnimeDetail)>> {
    static CACHE: OnceLock<Mutex<HashMap<ClaveDetalle, (Instant, AnimeDetail)>>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

fn detalle_cache_get(clave: ClaveDetalle) -> Option<AnimeDetail> {
    let c = detalle_cache().lock().unwrap_or_else(|e| e.into_inner());
    c.get(&clave)
        .filter(|(at, _)| at.elapsed() < Duration::from_secs(DETALLE_TTL_MIN * 60))
        .map(|(_, d)| d.clone())
}

fn detalle_cache_put(clave: ClaveDetalle, d: &AnimeDetail) {
    detalle_cache()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .insert(clave, (Instant::now(), d.clone()));
}

/// PREQUEL TV de cada media ya consultado (`None` = no tiene). Las relaciones
/// no cambian, y sin esto cada ficha de una saga larga volvía a subir toda la
/// cadena: hasta 12 peticiones de las 30 por minuto que da AniList.
fn precuela_cache() -> &'static Mutex<HashMap<u64, Option<u64>>> {
    static CACHE: OnceLock<Mutex<HashMap<u64, Option<u64>>>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

/// `Some(None)` = se sabe que no tiene precuela; `None` = no se sabe.
/// Memoria primero, después disco (no vence).
fn precuela_get(id: u64) -> Option<Option<u64>> {
    if let Some(p) = precuela_cache().lock().unwrap_or_else(|e| e.into_inner()).get(&id) {
        return Some(*p);
    }
    let (json, _) = crate::cache::anime_get("precuela", &id.to_string())?;
    let p = serde_json::from_str::<Option<u64>>(&json).ok()?;
    precuela_cache().lock().unwrap_or_else(|e| e.into_inner()).insert(id, p);
    Some(p)
}

fn precuela_put(id: u64, precuela: Option<u64>) {
    let previa = precuela_cache().lock().unwrap_or_else(|e| e.into_inner()).insert(id, precuela);
    if previa != Some(precuela) {
        let json = precuela.map(|p| p.to_string()).unwrap_or_else(|| "null".into());
        crate::cache::anime_put("precuela", &id.to_string(), &json);
    }
}

/// Sinopsis en español si TMDb la tiene; si no, la original que ya venía.
/// Silencioso a propósito: una traducción que falla no rompe la ficha.
pub(crate) async fn overview_es_or(
    original: String,
    ids: &AnimeIds,
    api_key: &str,
) -> String {
    let Some(tmdb_id) = ids.tmdb_id else { return original };
    crate::tmdb_overview_es(ids.tmdb_type.as_deref(), tmdb_id, api_key)
        .await
        .unwrap_or(original)
}

/// Formatos que cuentan como temporada real de la historia principal: un
/// PREQUEL en OVA/ONA/special/movie es una historia lateral, no "temporada
/// anterior", así que no debe sumar al número.
fn is_season_format(fmt: &str) -> bool {
    matches!(fmt, "TV" | "TV_SHORT")
}

/// El PREQUEL (TV) más cercano en `relations.edges`, si hay uno.
fn tv_prequel_id(m: &serde_json::Value) -> Option<u64> {
    m["relations"]["edges"].as_array()?.iter().find_map(|e| {
        if e["relationType"].as_str() != Some("PREQUEL") {
            return None;
        }
        let node = &e["node"];
        if !is_season_format(node["format"].as_str().unwrap_or("")) {
            return None;
        }
        node["id"].as_u64()
    })
}

/// AniList no tiene "número de temporada": cada entrega (ej. "... Season 2")
/// es un Media aparte, sin relación con el 1 salvo por `relations`. Subimos
/// la cadena de PREQUELs de formato TV contando saltos para saber si esto es
/// la temporada 1, 2, 3… Si un salto falla (AniList cae a medio camino) nos
/// quedamos con lo ya contado — el conteo es un detalle cosmético, nunca
/// motivo para romper la ficha completa.
async fn climb_season_number(first: &serde_json::Value) -> u32 {
    let mut n: u32 = 1;
    let mut next = tv_prequel_id(first);
    for _ in 0..12 {
        let Some(id) = next else { break };
        if let Some(p) = precuela_get(id) {
            n += 1;
            next = p;
            continue;
        }
        let query = "query ($id: Int) {
          Media(id: $id, type: ANIME) {
            relations { edges { relationType(version: 2) node { id format } } }
          }
        }";
        let Ok(data) = gql(query, serde_json::json!({ "id": id })).await else { break };
        let m = &data["Media"];
        if m.is_null() {
            break;
        }
        n += 1;
        next = tv_prequel_id(m);
        precuela_put(id, next);
    }
    n
}

/// Devuelve la ficha y dos datos para la caché: si salió completa (ani.zip
/// contestó, así que trae los ids cruzados) y si el anime ya terminó.
async fn detail_anilist(id: u64, api_key: &str) -> Result<(AnimeDetail, bool, bool), String> {
    let query = "query ($id: Int) {
      Media(id: $id, type: ANIME) {
        id idMal
        title { romaji english native }
        description(asHtml: false)
        coverImage { extraLarge large }
        bannerImage
        averageScore
        episodes
        duration
        genres
        format
        status
        startDate { year }
        trailer { id site }
        studios(isMain: true) { nodes { name } }
        relations { edges { relationType(version: 2) node { id format } } }
        characters(sort: ROLE, perPage: 12) {
          edges {
            node { name { full } image { large } }
            voiceActors(language: JAPANESE) { name { full } }
          }
        }
      }
    }";
    // AniList y ani.zip en paralelo: los IDs cruzados (kitsu/imdb) salen de
    // ani.zip; si ani.zip cae, el detalle igual sirve (sin ruta debrid kitsu).
    let (data, anizip) = tokio::join!(
        gql(query, serde_json::json!({ "id": id })),
        anizip_fetch(id)
    );
    let data = data?;
    let m = &data["Media"];
    if m.is_null() {
        return Err(format!("anilist: media {id} no encontrado"));
    }
    let ids = anizip.as_ref().map(extract_ids).unwrap_or_default();

    let format = s(&m["format"]);
    let is_movie = format.as_deref() == Some("MOVIE");
    let episode_count = m["episodes"].as_u64().map(|x| x as u32).or_else(|| {
        // En emisión: AniList aún no sabe el total → contamos lo emitido (ani.zip).
        anizip
            .as_ref()
            .ok()
            .and_then(|z| z["episodes"].as_object().map(|e| {
                e.keys().filter(|k| k.parse::<u32>().is_ok()).count() as u32
            }))
            .filter(|n| *n > 0)
    });

    let cast: Vec<PersonMini> = m["characters"]["edges"]
        .as_array()
        .map(|a| {
            a.iter()
                .filter_map(|e| {
                    let name = s(&e["node"]["name"]["full"])?;
                    let va = e["voiceActors"]
                        .as_array()
                        .and_then(|v| v.first())
                        .and_then(|v| s(&v["name"]["full"]));
                    Some(PersonMini {
                        id: 0, // sin página de persona TMDb: la UI no abre ficha
                        name,
                        profile_path: s(&e["node"]["image"]["large"]),
                        character: va, // se muestra como subtítulo: seiyū
                        job: None,
                    })
                })
                .collect()
        })
        .unwrap_or_default();

    let directors: Vec<PersonMini> = m["studios"]["nodes"]
        .as_array()
        .map(|a| {
            a.iter()
                .filter_map(|n| s(&n["name"]))
                .map(|name| PersonMini {
                    id: 0,
                    name,
                    profile_path: None,
                    character: None,
                    job: Some("Estudio".into()),
                })
                .collect()
        })
        .unwrap_or_default();

    let trailer_youtube = (s(&m["trailer"]["site"]).as_deref() == Some("youtube"))
        .then(|| s(&m["trailer"]["id"]))
        .flatten();

    let poster = s(&m["coverImage"]["extraLarge"]).or_else(|| s(&m["coverImage"]["large"]));
    let banner = s(&m["bannerImage"]);
    let year = m["startDate"]["year"].as_u64().map(|y| y.to_string()).unwrap_or_default();

    // AniList solo tiene sinopsis en inglés: si TMDb la tiene en español, gana.
    let overview = overview_es_or(
        s(&m["description"]).map(|d| strip_html(&d)).unwrap_or_default(),
        &ids,
        api_key,
    )
    .await;

    // Solo vale la pena subir la cadena de PREQUELs para series: una
    // película no tiene "temporada".
    let season_num = if is_movie { 1 } else { climb_season_number(m).await };

    let completo = anizip.is_ok();
    let terminado = m["status"].as_str() == Some("FINISHED");
    // De paso queda anotada la precuela de ESTE anime: cuando se abra su
    // secuela, la cadena ya no necesita preguntar por él.
    if !is_movie {
        precuela_put(id, tv_prequel_id(m));
    }
    let d = AnimeDetail {
        id: m["id"].as_u64().unwrap_or(id),
        media_type: if is_movie { "movie" } else { "tv" }.into(),
        title: media_title(m),
        overview,
        poster_path: poster.clone(),
        backdrop_path: banner.or(poster),
        vote_average: m["averageScore"].as_f64().map(|x| x / 10.0).unwrap_or(0.0) as f32,
        year: year.clone(),
        imdb_id: ids.imdb_id.clone(),
        runtime: m["duration"].as_u64().map(|x| x as u32),
        genres: m["genres"]
            .as_array()
            .map(|a| a.iter().filter_map(|g| g.as_str().map(genre_es)).collect())
            .unwrap_or_default(),
        directors,
        cast,
        images: Vec::new(),
        number_of_seasons: (!is_movie).then_some(1),
        seasons: if is_movie {
            Vec::new()
        } else {
            vec![SeasonMini {
                season_number: season_num,
                episode_count: episode_count.unwrap_or(0),
                name: "Episodios".into(),
                air_date: (!year.is_empty()).then(|| format!("{year}-01-01")),
                poster_path: None,
            }]
        },
        status: s(&m["status"]).map(|st| status_es(&st)),
        original_title: s(&m["title"]["romaji"]),
        is_anime: true,
        mal_id: id_num(&m["idMal"]).or(ids.mal_id),
        kitsu_id: ids.kitsu_id,
        anidb_id: ids.anidb_id,
        trailer_youtube,
        format,
    };
    Ok((d, completo, terminado))
}

/// Géneros AniList → etiqueta en español neutro para la UI.
pub(crate) fn genre_es(g: &str) -> String {
    match g {
        "Action" => "Acción",
        "Adventure" => "Aventura",
        "Comedy" => "Comedia",
        "Drama" => "Drama",
        "Ecchi" => "Ecchi",
        "Fantasy" => "Fantasía",
        "Horror" => "Terror",
        "Mahou Shoujo" => "Mahou Shoujo",
        "Mecha" => "Mecha",
        "Music" => "Música",
        "Mystery" => "Misterio",
        "Psychological" => "Psicológico",
        "Romance" => "Romance",
        "Sci-Fi" => "Ciencia ficción",
        "Slice of Life" => "Recuentos de la vida",
        "Sports" => "Deportes",
        "Supernatural" => "Sobrenatural",
        "Thriller" => "Suspenso",
        other => other,
    }
    .to_string()
}

fn status_es(st: &str) -> String {
    match st {
        "RELEASING" => "En emisión",
        "FINISHED" => "Finalizado",
        "NOT_YET_RELEASED" => "Próximamente",
        "CANCELLED" => "Cancelado",
        "HIATUS" => "En pausa",
        other => other,
    }
    .to_string()
}

// ========================================================================
// Smoke test del respaldo, contra la red. Ver nota en `kitsu.rs::tests`.
// cargo test --lib anilist -- --ignored --nocapture
// ========================================================================
#[cfg(test)]
mod tests {
    use super::*;

    /// "Qué ver después" tiene que responder con AniList sana o caída: con la
    /// API apagada, ani.zip traduce el id y contesta Kitsu. 16498 = Attack on
    /// Titan (id de AniList).
    #[tokio::test]
    #[ignore]
    async fn relacionados_responde_con_anilist_caida_o_no() {
        let r = anilist_relacionados(16498).await.expect("relacionados");
        assert!(!r.results.is_empty(), "sin nada que ofrecer al terminar");
        for it in &r.results {
            assert_ne!(it.id, 16498, "no se recomienda a sí mismo");
            assert!(it.name.as_deref().is_some_and(|n| !n.is_empty()));
        }
        let fuente = if crate::kitsu::split_id(r.results[0].id).is_some() {
            "kitsu"
        } else {
            "anilist"
        };
        eprintln!(
            "OK  fuente={fuente} | {} sugerencias | 1ª: {}",
            r.results.len(),
            r.results[0].name.clone().unwrap_or_default()
        );
    }

    /// La invariante que importa: la pestaña anime devuelve resultados, sirva
    /// quien sirva. Con AniList caída tiene que responder Kitsu; si AniList
    /// revive, responde ella. El test pasa en los dos casos a propósito — lo
    /// que NO puede pasar es que la pestaña quede vacía.
    #[tokio::test]
    #[ignore]
    async fn el_catalogo_anime_responde_igual() {
        // El comando en sí pide un AppHandle (cachea la página en disco), que
        // no existe en un test. Se replica su ruta sin cache: AniList y, si no
        // contesta, Kitsu.
        let sort = Some("POPULARITY_DESC".to_string());
        let r = match discover_anilist(1, sort.clone(), None, None, None, None, false).await {
            Ok(r) if !r.results.is_empty() => r,
            _ => crate::kitsu::discover(1, sort, None, None, None, None, false)
                .await
                .expect("catálogo"),
        };
        assert!(!r.results.is_empty(), "pestaña anime vacía");

        let first = r.results[0].id;
        let fuente = if crate::kitsu::split_id(first).is_some() { "kitsu" } else { "anilist" };

        // El detalle tiene que enrutar al MISMO catálogo que sirvió la lista.
        // Sin key de TMDb: la sinopsis queda en inglés, que es justo lo que
        // este test NO mira. La traducción tiene su propio test.
        let d = anilist_detail(first, None).await.expect("detalle");
        assert_eq!(d.id, first, "el detalle cambió de id → se enrutó a la fuente equivocada");
        assert!(!d.title.is_empty());

        eprintln!("OK  fuente={fuente} | {} | {} | kitsu_id={:?}", d.title, d.year, d.kitsu_id);
    }

    /// El caso que motivó `climb_season_number`: AniList trata cada temporada
    /// como un Media aparte, así que "Skeleton Knight... Season 2" (185542)
    /// venía marcado como "Temporada 1" a secas. 185542 → PREQUEL TV 132474
    /// (temporada 1, sin PREQUEL propio) → la cadena tiene que dar 2.
    #[tokio::test]
    #[ignore]
    async fn temporada_2_de_una_saga_no_se_muestra_como_1() {
        let (d, _, _) = detail_anilist(185542, "").await.expect("detalle");
        assert_eq!(d.title, "Skeleton Knight in Another World Season 2");
        assert_eq!(
            d.seasons.first().map(|s| s.season_number),
            Some(2),
            "no subió la cadena de PREQUEL TV"
        );
    }
}
