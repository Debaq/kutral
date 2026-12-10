<script module lang="ts">
  // Fuentes ya vistas y descartadas, por título y capítulo, mientras dura la
  // app abierta: reabrir el selector no vuelve a ofrecer como nueva la que se
  // cortó.
  const probadasPorCap = new Map<string, string[]>();
</script>

<script lang="ts">
  import FondoDifuminado from "$lib/ui/FondoDifuminado.svelte";
  import Spinner from "$lib/ui/Spinner.svelte";
  // Lista de fuentes torrent (estilo Stremio) para reproducir vía RealDebrid+mpv.
  // Autocontenido: hace la búsqueda, marca cacheadas (⚡), resuelve y lanza mpv.
  // Maneja su propio teclado (flechas/Enter/Esc) porque en este modo el page
  // no procesa navegación.
  import { invoke } from "@tauri-apps/api/core";
  import { player, setNowPlaying } from "$lib/playerState.svelte";
  import { elegirPistaSub, mejorAudio, pistaDelIdioma } from "$lib/pistas";
  import { esFinReal, type FinPayload } from "$lib/finVideo";
  import { listen, type UnlistenFn } from "@tauri-apps/api/event";
  import { config, idiomaContenido, nombreIdioma, varianteEs } from "$lib/config.svelte";
  import { WEB_PLAYER_ENABLED } from "$lib/features";
  import { notify } from "$lib/notifStore.svelte";
  import {
    addTorrent,
    torrentStatus,
    removeTorrent,
    startQueuePoll,
    fmtBytes,
    fmtSpeed,
    fmtEta,
    type TorrentStatus,
  } from "$lib/torrents.svelte";
  import {
    QLABEL,
    HARDSUB_LABEL,
    ordenarFuentes,
    stack,
    cabeEnLocal,
    prefScore,
    infoChips,
    fmtSize,
    nombreProveedor,
    QRANK,
    langScore,
    idiomaComprobado,
    dialectoNombre,
    esPack,
    type Src,
  } from "$lib/fuentes";
  import { encolar as encolarPendiente } from "$lib/colaDescargas.svelte";
  import { bajarFuente, puedeBajar, sePuedeBajar } from "$lib/bajar";
  import {
    iniciarVigilancia,
    detenerVigilancia,
    fmtBps,
    type MotivoRendicion,
  } from "$lib/cacheWatch.svelte";
  import {
    fallaRd,
    anotarFallaRd,
    olvidarFallaRd,
    okRd,
    anotarOkRd,
    type FallaRd,
  } from "$lib/rdFallas.svelte";
  import {
    descargaUsable,
    descargaEnCurso,
    adoptarDeSesion,
    registrarDescarga,
    olvidarDescarga,
    estadoDescarga,
  } from "$lib/descargas.svelte";
  import {
    cast,
    tvLista,
    rasgosDe,
    audioQueSuena,
    evaluar,
    aprenderFalla,
    aprenderMudo,
    aprenderCiego,
    rasgosActuales,
    seguir as seguirEnTv,
    cambiarRasgos,
    control as castControl,
    darGracia,
    detener as castDetener,
    registrar as registrarTv,
    vigilarVentana,
    saltar as castSaltar,
    nombreAudio,
    nombreVideo,
    fmtTiempo,
    type CastStatus,
    type ProbeTrack,
    type ParaTv,
    type CastTv,
  } from "$lib/cast.svelte";
  import {
    buscarSubtitulos,
    claveSub,
    enlaceSub,
    idiomaSubs,
    mejorSubtitulo,
    type OpcionSub,
  } from "$lib/subtitulos";
  import { contextoActual } from "$lib/historial.svelte";
  import { buscarFuentes } from "$lib/precarga";
  import { veredictoGuardado, guardarVeredicto } from "$lib/idiomaFuentes";
  import {
    pistaDe,
    recordarPack,
    capituloDelPack,
    hayPack,
    type ArchivoPack,
    type Resuelto,
  } from "$lib/pack";

  // Pista real del contenedor leída de mpv (verdad del archivo).
  type MpvTrack = {
    id: number;
    kind: string; // "audio" | "sub"
    lang: string;
    title: string;
    selected: boolean;
    forced: boolean;
  };


  let {
    imdbId,
    kind,
    clave = "",
    season = null,
    episode = null,
    title,
    originalTitle = null,
    backdrop = null,
    kitsuId = null,
    tmdbId = null,
    anio = null,
    rdLinked,
    autoplay = false,
    vecinos = { anterior: false, siguiente: false },
    descargarSolo = false,
    retomarSegundos = 0,
    onClose,
    onWeb,
    onLanzado,
  }: {
    imdbId: string;
    kind: "movie" | "series" | "anime";
    // Clave del título en el historial/descargas (imdb, o `anilist:<id>` en
    // anime). Sin ella no se puede saber si la copia local es de esta película.
    clave?: string;
    season?: number | null;
    episode?: number | null;
    title: string;
    // Título ROMAJI (AniList `original_title`). jkanime no indexa títulos en
    // inglés: sin esto, "Frieren: Beyond Journey's End" no encuentra nada.
    originalTitle?: string | null;
    backdrop?: string | null;
    // ID Kitsu (anime, mapeado vía ani.zip): habilita Torrentio kitsu:{id}:{ep}
    // en kodios. Permite reproducir anime SIN imdb_id.
    kitsuId?: number | null;
    // TMDb del título (null en anime de AniList): emparejamiento exacto en
    // los sitios que lo publican (pelispanda).
    tmdbId?: number | null;
    // Año: los sitios que se emparejan por título lo usan para no confundir
    // películas homónimas.
    anio?: number | null;
    rdLinked: boolean;
    autoplay?: boolean;
    /** Hay capítulo anterior / siguiente: el bar del reproductor los ofrece. */
    vecinos?: { anterior: boolean; siguiente: boolean };
    /**
     * Modo "bajar para después": la lista no reproduce nada, encola la fuente
     * elegida y vuelve. Misma búsqueda y mismo orden que al reproducir — lo
     * único que cambia es qué pasa al elegir.
     */
    descargarSolo?: boolean;
    /** Segundo desde el que arranca mpv (historial). 0 = desde el principio. */
    retomarSegundos?: number;
    onClose: () => void;
    onWeb: () => void;
    /** Justo antes de entregarle el video a mpv (o a la TV). */
    onLanzado?: () => void;
  } = $props();

  let loading = $state(true);
  let error = $state("");
  let sources = $state<Src[]>([]);
  // Familia de fuente en pantalla. Un anime devuelve ~50 torrents y 1 enlace
  // directo: sin este filtro la fuente en español queda perdida entre releases
  // japoneses.
  type Fam = "all" | "hardsub" | "torrent";
  let famFilter = $state<Fam>("all");
  // Filtro de idioma (L) y orden (O) de la lista. Solo cambian lo que se ve
  // al elegir a mano: lo que arranca solo va siempre con el recomendado.
  type FiltroIdioma = "todos" | "tuyo" | "latino" | "castellano";
  let filtroIdioma = $state<FiltroIdioma>("todos");
  type Orden = "rec" | "calidad" | "liviana" | "idioma";
  let orden = $state<Orden>("rec");
  // I: el nombre crudo del release. Casi siempre es ruido; a veces hace falta.
  let verInfo = $state(false);
  let focusIdx = $state(0);
  let resolving = $state(false);
  let resolvingMsg = $state("");
  // Debajo del mensaje de espera: qué fuente se está probando (calidad ·
  // proveedor). Sin esto "Probando fuente 3 de 12" no decía cuál.
  let resolvingDetalle = $state("");
  // Pantalla "Buscando fuentes": en qué etapa va y hace cuánto. Antes era un
  // spinner mudo y con un buscador lento no se sabía si estaba colgado.
  let cargaMsg = $state("Buscando fuentes…");
  let cargaSeg = $state(0);
  $effect(() => {
    if (!loading) return;
    cargaSeg = 0;
    const id = setInterval(() => cargaSeg++, 1000);
    return () => clearInterval(id);
  });
  let playing = $state(false);
  // Cuándo arrancó el video (ms). Enter recién abierto suele ser el mismo
  // Enter (o su repetición) que eligió la fuente: no debe cortarlo.
  let playingDesde = 0;
  const GRACIA_ENTER_MS = 1500;
  let playingTitle = $state("");
  // El botón "Cambiar fuente" del reproductor cierra mpv igual que salir, pero
  // no significa lo mismo: hay que quedarse en la lista para elegir otra, no
  // devolver al catálogo. El backend avisa antes de cerrar (ver mpv_embed.rs).
  let cambiandoFuente = false;
  // El video llegó al final SOLO (evento "mpv:fin" del backend). Quien decide
  // qué sigue es la página (menú en películas, próximo capítulo en series), así
  // que acá solo hay que no tratarlo como un cierre normal.
  let terminoSolo = false;
  // Se cerró a propósito el capítulo anterior que seguía en pantalla (ver
  // desdePack): ese cierre no es "salir".
  let soltandoVideo = false;
  let mpvPoll: ReturnType<typeof setInterval> | null = null;

  // Plan B: descarga local del torrent cuando el debrid lo bloquea (451/DMCA).
  let torrenting = $state(false);
  let torrentMsg = $state("");
  let torrentStat = $state<TorrentStatus | null>(null);
  // Swarm lento: pasado este tiempo sin buffer listo ofrecemos pasarlo a la cola.
  let torrentSlow = $state(false);
  let torrentId: number | null = null;
  // El torrent de la espera ya estaba en la sesión: cancelar no lo borra.
  let torrentReutilizado = false;
  let torrentHash = "";
  let torrentSrc: Src | null = null;
  // Lo que suena viene de la descarga local, no del debrid. Se avisa en pantalla
  // y en el centro de notificaciones: el usuario tiene que saber que ahí está
  // bajando (y compartiendo) el archivo él mismo.
  let desdeTorrent = $state(false);

  // ---- Descubrir en la TV (ver cast.svelte.ts) ----
  // Destino de ESTA reproducción: siempre empieza en este equipo (ahí se
  // elige audio y subtítulos) y T desde la lista lo cambia. Lo normal es ver
  // aquí y después "Pasar a la TV" desde el reproductor.
  let destinoTv = $state(false);
  // Lo que está sonando en mpv, para "Pasar a la TV".
  let enMpv: { url: string; s: Src } | null = null;
  // Pantalla "Pasar a la TV": qué se lleva y qué cambia allá. null = cerrada.
  let aTv = $state<{ info: ParaTv; avisos: string[] } | null>(null);
  let aTvFoco = $state(0);
  let aTvBuscando = $state(false);
  // Pista de audio y corrimiento de subtítulos en la TV (para recargar igual).
  let castAudio = $state(1);
  let castDesfase = $state(0);
  // Pistas del archivo en la TV (menú Audio) y el subtítulo que lleva.
  let castTracks = $state<ProbeTrack[]>([]);
  let castSubs: string | null = null;
  // Submenú de los controles de la TV. null = los botones de siempre.
  let menuTv = $state<"audio" | "sync" | null>(null);
  // Corrimiento elegido que todavía no se mandó (se junta: cada envío recarga).
  let syncPendiente = $state<number | null>(null);
  let syncTimer: ReturnType<typeof setTimeout> | null = null;
  // Transmitiendo: el picker muestra los controles de la TV en vez de mpv.
  let casting = $state(false);
  let castFoco = $state(0);
  let castTvNombre = $state("");
  // Fuente que está en la TV: "No se oye"/"No se ve" sigue con la de abajo.
  let castSrc: Src | null = null;
  // Esc mientras la TV carga: cortar y no seguir probando.
  let castCancel = false;
  // Lo que se mandó a la TV, para recargarlo en el mismo minuto con otros
  // subtítulos (el receptor no deja cambiar la pista sin volver a cargar).
  let castEnvio: Record<string, unknown> | null = null;
  // Menú de subtítulos en la TV: null = cerrado.
  let subsTv = $state<OpcionSub[] | null>(null);
  let buscandoSubsTv = $state(false);
  let subsTvActual = $state("");
  // La transmisión terminó desde la TV (su control, otra app, se apagó): el
  // segundo en que iba, para ofrecer seguir aquí. null = sigue en la TV.
  let tvTermino = $state<number | null>(null);
  // Última posición y duración que informó la TV, y si ya respondió alguna vez
  // (recién lanzada, cast.estado todavía no llegó y no es que haya terminado).
  let tvPos = 0;
  let tvDur = 0;
  let tvVista = false;
  // Segundo desde el que retomar al cambiar de versión ("No se oye"/"No se ve").
  let desdeForzado: number | null = null;
  // Nombre del archivo del torrent local: su stream (127.0.0.1) no dice la
  // extensión y la TV necesita saber si es MKV o MP4.
  let archivoTorrent = "";
  // Está sonando la copia que ya estaba en el disco: ni debrid ni swarm. Se
  // avisa en pantalla porque explica por qué arrancó al instante.
  let desdeLocal = $state(false);
  // Modo descarga: mensaje de la pantalla de "encolando".
  let encolando = $state(false);
  // La red no da para ver esto en vivo: pantalla con las dos salidas reales
  // (bajarla y verla después, o seguir igual). Ver cacheWatch.
  let rendicion = $state<MotivoRendicion | null>(null);
  // Se eligió una fuente que RD ya no pudo abrir (rdFallas): se explica y se
  // ofrece verla por torrent en vez de volver a gastar el intento.
  let avisoRd = $state<{ i: number; s: Src; falla: FallaRd } | null>(null);
  let avisoRdFoco = $state(0);
  // Antes de reproducir solo (sin que se haya elegido la fuente) se ofrece lo
  // que hay si: otras versiones están bloqueadas por DMCA en RD (por torrent
  // sí se ven y pueden traer el audio o los subtítulos que esta no tiene), o
  // la que abrió no trae el idioma elegido. Sin respuesta, a los OFERTA_SEG
  // arranca la que abrió.
  const OFERTA_SEG = 10;
  type Oferta = { url: string; s: Src; n: number; sinIdioma: boolean; revisadas: number };
  let oferta = $state<Oferta | null>(null);
  let ofertaSeg = $state(0);
  let ofertaFoco = $state(0);
  let ofertaTimer: ReturnType<typeof setInterval> | null = null;
  // Tocar las flechas (o pasar el mouse por "las otras") detiene la cuenta:
  // quien está decidiendo no debe ver que arranca sola a mitad de leer.
  let ofertaPausada = $state(false);
  function pausarOferta() {
    if (ofertaTimer) clearInterval(ofertaTimer);
    ofertaTimer = null;
    ofertaPausada = true;
  }
  // Aviso sobre la lista (no es un error): "ninguna abrió en RD, elige una".
  let avisoLista = $state("");
  // Lo que estaba sonando cuando la red se rindió, para poder retomarlo.
  let rendicionSrc: { url: string; s: Src } | null = null;
  // El usuario eligió seguir viendo igual: no se le vuelve a ofrecer nada.
  let sinRendirse = false;
  // Fuentes que ya se vieron y se descartaron desde el reproductor. Se marcan
  // como "ya probada". Por hash (o URL), no por título: dos releases con el
  // mismo nombre de distintos proveedores se marcaban juntos.
  // Viven en probadasPorCap (sobreviven al cerrar el selector); `probadasVer`
  // avisa a la vista cuando se agrega una.
  const capProbadas = $derived(`${clave || imdbId}|${season ?? ""}|${episode ?? ""}`);
  let probadasVer = $state(0);
  const descartadas = $derived.by(() => {
    void probadasVer;
    return probadasPorCap.get(capProbadas) ?? [];
  });
  function idFuente(s: Src): string {
    return hashDe(s)?.toLowerCase() || s.url || s.title;
  }
  function esProbada(s: Src): boolean {
    return descartadas.includes(idFuente(s));
  }
  function descartar(s: Src) {
    const id = idFuente(s);
    const lista = probadasPorCap.get(capProbadas) ?? [];
    if (lista.includes(id)) return;
    probadasPorCap.set(capProbadas, [...lista, id]);
    probadasVer++;
  }
  // La que está sonando en mpv (para marcarla al volver a la lista).
  let playingSrc: Src | null = null;
  let torrentCancel = false;
  // Cerrado el selector, lo que quedaba en vuelo (probar fuentes en el debrid,
  // esperar un torrent) no puede terminar abriendo el reproductor: volver a
  // entrar arrancaba otra búsqueda y las dos lanzaban mpv una encima de otra.
  let vivo = true;
  // Lo mismo dentro del selector abierto: cada playFrom/desdePack toma un
  // número de intento. Esc durante "Probando fuente…" (o elegir otra fuente)
  // lo invalida, y el intento viejo sale sin tocar nada en vez de abrir el
  // reproductor cuando el debrid termina de resolver.
  let intento = 0;
  // El usuario canceló: en esta apertura ya nada arranca solo (load no
  // vuelve a lanzar la mejor fuente por su cuenta).
  let cancelado = false;
  function cancelarIntento() {
    intento++;
    cancelado = true;
  }
  $effect(() => () => {
    vivo = false;
    torrentCancel = true;
    if (ofertaTimer) clearInterval(ofertaTimer);
  });
  const SLOW_AFTER_MS = 45_000;

  // Índices de navegación: filas (0..n-1), luego "web" (n), luego "volver" (n+1).
  // Con el player web apagado (WEB_PLAYER_ENABLED) el pie pierde un botón, así
  // que los índices se corren: si no, quedaría un slot fantasma que el teclado
  // recorre sin nada enfocado y "volver" no respondería al Enter.
  // "Enlace directo" = fuentes web: el HLS con sub quemado y las copias en
  // hosters vía Real-Debrid (que pueden ser doblaje, sin hardsub).
  const esWeb = (s: Src) => !!(s.hardsub || s.links?.length);
  const nHardsub = $derived(sources.filter(esWeb).length);
  const nTorrent = $derived(sources.length - nHardsub);
  // Las pestañas solo aparecen si de verdad hay dos familias entre las que
  // elegir. Con una sola serían ruido en pantalla.
  const showTabs = $derived(nHardsub > 0 && nTorrent > 0);
  const TABS: { id: Fam; label: string }[] = [
    { id: "all", label: "Todas" },
    { id: "hardsub", label: "🔗 Web" },
    { id: "torrent", label: "🧲 Torrent" },
  ];
  function tabCount(f: Fam): number {
    return f === "all" ? sources.length : f === "hardsub" ? nHardsub : nTorrent;
  }

  // La lista que se ve Y sobre la que se reproduce. Todo lo demás (foco,
  // índices del pie, salto a la siguiente fuente) va contra esto: si el usuario
  // eligió "Enlace directo", caer a un torrent japonés traicionaría la elección.
  // El filtro de idioma (L) se suma al de familia.
  const view = $derived(
    sources.filter(
      (s) => (famFilter === "all" || (famFilter === "hardsub") === esWeb(s)) && pasaIdioma(s),
    ),
  );

  // ---- Idioma, filtros y orden de la lista ----------------------------------

  /**
   * ¿Trae lo que pediste? Doblado: audio en tu idioma. Subtitulado: subtítulos
   * (o un audio) en el idioma de los subtítulos. Lo comprobado en el archivo
   * manda; si no, lo que promete el nombre.
   */
  function enTuIdioma(s: Src): boolean {
    if (s._es === "none") return false;
    if (config.subMode === "dub") {
      if (s._es === "audio") return true;
      if (s._es === "subs") return false;
      return langScore(s) >= 4;
    }
    if (s._es === "audio" || s._es === "subs") return true;
    if (s.hardsub) {
      return idiomaSubs() === "es" ? s.hardsub === "lat" || s.hardsub === "cast" : s.hardsub === idiomaSubs();
    }
    return langScore(s) >= 4;
  }
  function idiomaPedido(): string {
    return config.subMode === "dub"
      ? `con audio en ${nombreIdioma(idiomaContenido())}`
      : `con subtítulos en ${idiomaProbe().texto}`;
  }

  function pasaIdioma(s: Src): boolean {
    if (filtroIdioma === "todos" || s.local) return true;
    if (filtroIdioma === "tuyo") return enTuIdioma(s);
    return s._es !== "none" && dialectoNombre(s) === filtroIdioma;
  }
  const FILTROS = $derived<FiltroIdioma[]>(
    idiomaContenido() === "es" ? ["todos", "tuyo", "latino", "castellano"] : ["todos", "tuyo"],
  );
  function etiquetaFiltro(f: FiltroIdioma): string {
    if (f === "todos") return "Todos los idiomas";
    if (f === "tuyo") return idiomaPedido().replace(/^c/, "C");
    return f === "latino" ? "Latino" : "Castellano";
  }
  function cicloIdioma() {
    const i = FILTROS.indexOf(filtroIdioma);
    filtroIdioma = FILTROS[(i + 1) % FILTROS.length];
    focusIdx = 0;
    scrollFocused();
  }

  const ORDENES: { id: Orden; label: string }[] = [
    { id: "rec", label: "Recomendado" },
    { id: "calidad", label: "Mejor calidad" },
    { id: "liviana", label: "Más liviana" },
    { id: "idioma", label: "Idioma primero" },
  ];
  function cicloOrden() {
    const i = ORDENES.findIndex((o) => o.id === orden);
    orden = ORDENES[(i + 1) % ORDENES.length].id;
    reordenar();
  }
  /**
   * Reordena la lista con el criterio elegido. Parte siempre del recomendado
   * (sort estable): a igual calidad o peso, sigue mandando el resto. La copia
   * del equipo queda primera pase lo que pase.
   */
  function reordenar() {
    const locales = sources.filter((x) => x.local);
    const red = sources.filter((x) => !x.local);
    ordenarFuentes(red, kind, esProbada);
    const cam = (a: Src, b: Src) => (a.quality === "cam" ? 1 : 0) - (b.quality === "cam" ? 1 : 0);
    // Un pack pesa lo de la temporada entera: no compite en "más liviana".
    const peso = (x: Src) => (x.size_bytes && !esPack(x, kind) ? x.size_bytes : Number.MAX_SAFE_INTEGER);
    if (orden === "calidad") {
      red.sort((a, b) => cam(a, b) || (QRANK[b.quality] || 0) - (QRANK[a.quality] || 0));
    } else if (orden === "liviana") {
      red.sort((a, b) => cam(a, b) || peso(a) - peso(b));
    } else if (orden === "idioma") {
      red.sort(
        (a, b) =>
          idiomaComprobado(b) - idiomaComprobado(a) ||
          (enTuIdioma(b) ? 1 : 0) - (enTuIdioma(a) ? 1 : 0) ||
          langScore(b) - langScore(a),
      );
    }
    sources = [...locales, ...red];
    agrupar();
    focusIdx = 0;
    scrollFocused();
  }

  /** V: muestra las versiones parecidas que stack() juntó en esta fila. */
  function desapilar(s: Src | undefined) {
    const vs = s?._variantes;
    if (!s || !vs?.length) return;
    const i = sources.indexOf(s);
    if (i < 0) return;
    for (const v of vs) {
      v._variante = true;
      v._sec = s._sec;
    }
    recordarIdiomas(vs);
    s._variantes = [];
    s._count = 1;
    sources = [...sources.slice(0, i + 1), ...vs, ...sources.slice(i + 1)];
  }

  // Una línea bajo el título: cuántas hay, cuántas abren ya y cuántas traen
  // lo que pediste.
  const resumen = $derived.by(() => {
    const n = sources.length;
    if (!n) return "";
    const ya = sources.filter((x) => x.local || x.rd_cached || x.hardsub).length;
    const tuyas = sources.filter(enTuIdioma).length;
    return [
      `${n} ${n === 1 ? "fuente" : "fuentes"}`,
      ya ? `${ya} ${ya === 1 ? "abre" : "abren"} ya` : "",
      `${tuyas} ${idiomaPedido()}`,
    ]
      .filter(Boolean)
      .join(" · ");
  });

  /** Por qué la primera es la primera, en pocas palabras. */
  function motivoRec(s: Src): string {
    const p: string[] = [];
    if (prefScore(s, kind)) p.push("tu fuente preferida");
    const idi = idiomaProbe().texto;
    const d = dialectoNombre(s);
    if (s._es === "audio") p.push(`audio en ${idi} ✓`);
    else if (s._es === "subs") p.push(`subtítulos en ${idi} ✓`);
    else if (d) p.push(d);
    const q = QLABEL[s.quality];
    if (q && q !== "—") p.push(q);
    if (s.local) p.push("en tu equipo");
    else if (s.rd_cached || s.hardsub) p.push("abre ya");
    return p.join(" · ");
  }
  function tituloSeccion(s: Src): string {
    switch (s._sec) {
      case "rec": {
        const m = motivoRec(s);
        return `⭐ Recomendada${m ? ` · ${m}` : ""}`;
      }
      case "idioma":
        return `${config.subMode === "dub" ? "🗣" : "💬"} ${idiomaPedido().replace(/^c/, "C")}`;
      case "otras":
        return "Otras versiones";
      case "noabren":
        return "🧲 Real-Debrid no las abre · se ven por torrent";
    }
    return "";
  }

  // Pie: [Ver en web] · Rebuscar fuentes · Volver.
  const total = $derived(view.length + (WEB_PLAYER_ENABLED ? 3 : 2));
  const webIdx = $derived(WEB_PLAYER_ENABLED ? view.length : -1);
  const rebuscarIdx = $derived(view.length + (WEB_PLAYER_ENABLED ? 1 : 0));
  const backIdx = $derived(rebuscarIdx + 1);

  function setFam(f: Fam) {
    if (famFilter === f) return;
    famFilter = f;
    focusIdx = 0; // los índices viejos apuntan a otra lista
    scrollFocused();
  }

  /// Cambia de pestaña con ←/→ (mando y teclado). Solo entre las que existen.
  function cycleFam(d: number) {
    if (!showTabs) return;
    const i = TABS.findIndex((t) => t.id === famFilter);
    const next = TABS[(i + d + TABS.length) % TABS.length];
    setFam(next.id);
  }

  // La copia que ya está en el disco, como una fuente más de la lista. Es la
  // mejor de todas: sin red, sin debrid, sin swarm y arranca al instante.
  function srcDeDescarga(f: {
    release_title: string;
    ruta: string;
    info_hash: string;
    quality: string;
    size_bytes: number;
  }): Src {
    return {
      source: "En tu equipo",
      title: f.release_title,
      magnet: null,
      url: f.ruta, // mpv abre rutas locales igual que URLs
      info_hash: f.info_hash,
      size_bytes: f.size_bytes || null,
      seeders: null,
      quality: f.quality || "unknown",
      rd_cached: null,
      hardsub: null,
      local: true,
    };
  }

  // La que todavía está bajando: se ve desde el MISMO torrent de la sesión
  // (el magnet con solo el hash basta, ya está gestionado), que sigue bajando
  // en orden mientras se mira. Sin `url`: playFrom la manda a playViaTorrent.
  function srcDeBajada(f: {
    release_title: string;
    ruta: string;
    info_hash: string;
    quality: string;
    size_bytes: number;
  }): Src {
    return {
      ...srcDeDescarga(f),
      source: "En tu equipo (bajando)",
      url: null,
      magnet: `magnet:?xt=urn:btih:${f.info_hash}`,
      filename: f.ruta.split(/[\\/]/).pop() || null,
    };
  }

  async function load() {
    loading = true;
    cargaMsg = "Buscando fuentes…";
    error = "";
    try {
      // Anime sin temporada/episodio = película anime (formato MOVIE):
      // kodios usa la forma movie (kitsu:{id} / título sin nº de episodio).
      if (kind === "series" && (season == null || episode == null)) {
        error = "Falta temporada/episodio.";
        return;
      }

      // La que quedó bajando de antes, mirada contra la sesión torrent: si
      // terminó la marca completa, si ya no existe la olvida. Va antes que
      // todo lo demás para que lo de abajo vea el estado real.
      const enCurso = await descargaEnCurso(clave, season ?? -1, episode ?? -1);

      if (descargarSolo) {
        // Bajar dos veces lo mismo es exactamente lo que esto viene a evitar.
        const est = estadoDescarga(clave, season ?? -1, episode ?? -1);
        if (est) {
          notify(
            "info",
            est === "completa" ? "Ya está en tu equipo" : "Ya se está bajando",
            title,
          );
          onClose();
          return;
        }
        if (!puedeBajar()) {
          error =
            'Para bajar títulos vincula Real-Debrid o activa "Descarga local" en Configuración.';
          return;
        }
      }

      // ¿Ya la bajaste antes? La copia en disco gana a cualquier fuente de la
      // red, así que se busca ANTES de scrapear: en modo automático ni
      // siquiera hace falta salir a buscar nada.
      // A medias también cuenta: se ve desde el torrent que ya baja en vez
      // de arrancar otro.
      let local: Src | null = null;
      const fila = await descargaUsable(clave, season ?? -1, episode ?? -1);
      if (fila) {
        local = srcDeDescarga(fila);
        dbg(`copia local: ${fila.ruta}`);
      } else if (enCurso) {
        local = srcDeBajada(enCurso.fila);
        dbg(`bajando en local (${Math.round(enCurso.torrent.pct)}%): ${enCurso.fila.ruta}`);
      }
      // El botón del menú ya avisó que es la versión del equipo: se abre aunque
      // la selección de fuentes esté en manual. Para elegir otra está
      // "Buscar otras fuentes" (sin autoplay).
      if (local && autoplay && !cancelado) {
        sources = [local];
        loading = false;
        await playFrom(0);
        if (playing || casting || torrentCancel) return;
        dbg(cancelado ? "cancelado con Esc → a buscar fuentes" : "la copia local no abrió → a buscar fuentes");
        // No abrió (archivo corrupto, códec imposible): se olvida y se sigue
        // por el camino normal. Un archivo que no se puede ver no es una
        // copia local. Salvo en la TV: ahí puede ser solo que ESA TV no la
        // reproduce, y en el equipo sí se ve. La que baja no se olvida: lo
        // que falló puede ser solo que todavía no hay peers. Si el usuario
        // canceló no se sabe si abría: se conserva.
        if (cancelado) {
          // sigue a la lista con la copia local primera
        } else if (fila && !destinoTv) {
          await olvidarDescarga(fila.clave, fila.season, fila.episode, fila.info_hash);
          local = null;
        } else if (!fila) {
          local = null;
        }
        loading = true;
        error = "";
      }

      // Capítulo del pack que venía sonando: sale del mismo torrent, sin
      // buscar ni elegir de nuevo.
      if (autoplay && !cancelado && !descargarSolo && !local && (await desdePack())) return;

      let srcs: Src[];
      try {
        // La ficha ya las pidió al abrirse (precarga.ts): casi siempre llegan listas.
        cargaMsg = "Preguntando a los buscadores de fuentes…";
        srcs = await buscarFuentes({
          imdbId,
          kind,
          title,
          originalTitle: originalTitle ?? null,
          season: season ?? null,
          episode: episode ?? null,
          kitsuId: kitsuId ?? null,
          tmdbId: tmdbId ?? null,
          anio: anio ?? null,
        });
      } catch (e) {
        // Sin internet no hay scrapers, pero la copia del disco sí se puede
        // ver: sería absurdo mostrar "no hay fuentes" teniéndola acá al lado.
        if (!local) throw e;
        dbg(`búsqueda falló pero hay copia local: ${String(e).slice(0, 60)}`);
        sources = [local];
        loading = false;
        if (autoplay && !cancelado && config.sourceSelect === "auto") void playFrom(0);
        return;
      }
      if (rdLinked) {
        cargaMsg = `${srcs.length} encontradas · revisando cuáles abren al instante…`;
        const hashes = srcs.map((s) => s.info_hash).filter(Boolean) as string[];
        try {
          const cached = await invoke<string[]>("rd_instant_available", { hashes });
          const set = new Set(cached.map((h) => h.toLowerCase()));
          for (const s of srcs) {
            if (s.info_hash) s.rd_cached = set.has(s.info_hash.toLowerCase());
          }
        } catch {
          /* cache check best-effort */
        }
        // La que RD ya abrió hace poco sigue en la cuenta: abre al instante.
        for (const s of srcs) if (okRd(hashDe(s))) s.rd_cached = true;
      }
      // Lo ya comprobado de cada versión entra al orden (idiomaComprobado).
      recordarIdiomas(srcs);
      ordenarFuentes(srcs, kind, esProbada);
      if (!vivo) return;

      // El torrent de una de estas fuentes ya está en la sesión aunque no
      // haya fila que lo ate al título: se ve desde ahí, no desde el debrid.
      if (!local && !descargarSolo && season == null && episode == null) {
        const adoptada = await adoptarDeSesion(
          clave,
          srcs.map((s) => ({ info_hash: hashDe(s), title: s.title, quality: s.quality })),
        );
        if (adoptada) {
          local = adoptada.torrent.finished
            ? srcDeDescarga(adoptada.fila)
            : srcDeBajada(adoptada.fila);
          dbg(`ya estaba en la sesión torrent: ${adoptada.fila.ruta}`);
        }
      }

      if (descargarSolo) {
        // Solo se puede bajar lo que es torrent: un enlace directo de web no
        // tiene magnet que darle al cliente.
        sources = stack(srcs).filter(sePuedeBajar);
        if (!sources.length) {
          error = "No hay ningún torrent para bajar de este título.";
        } else if (config.sourceSelect === "auto") {
          // Mismo criterio que el plan B al reproducir: la mejor que quepa
          // dentro del techo que el usuario puso en Configuración.
          const mejor = sources.find(cabeEnLocal);
          if (mejor) {
            loading = false;
            void encolar(mejor);
          } else {
            error =
              `Todas las fuentes superan tu tope de descarga ` +
              `(${QLABEL[config.torrentMaxQuality]} y ${config.torrentMaxGb} GB). ` +
              `Súbelo en Configuración, o elige una a mano.`;
          }
        } else {
          agrupar();
        }
        return;
      }

      // La copia local va SIEMPRE primera: ninguna fuente de la red le gana.
      // Las copias en hosters solo abren con Real-Debrid: sin él, no se listan.
      const red = stack(srcs).filter((x) => rdLinked || !x.links?.length);
      sources = local ? [local, ...red] : red;
      // Lo que va a arrancar solo no se secciona: el orden de prueba es el
      // recomendado tal cual (las secciones son para elegir a mano).
      agrupar(!(autoplay && !cancelado && config.sourceSelect === "auto"));
      if (!sources.length) {
        error = "No encontramos fuentes para esta película.";
      } else if (autoplay && !cancelado && config.sourceSelect === "auto") {
        // ⚡ Ver con RealDebrid en modo automático: reproduce directo la mejor
        // (ya ordenada: preferida > cacheada > idioma > calidad > seeders).
        loading = false;
        void playFrom(0);
        return;
      }
      // Modo manual: aunque se haya pedido autoplay, mostramos el selector con
      // la mejor fuente ya enfocada (focusIdx=0) para elegir con un Enter.
    } catch (e) {
      // Casi siempre es la red o un buscador caído: frase humana, el detalle
      // al final, y "Rebuscar fuentes" queda a mano en el pie.
      error = `No se pudo buscar fuentes. Revisa la conexión y prueba "🔄 Rebuscar fuentes". (${String(e).slice(0, 120)})`;
    } finally {
      loading = false;
    }
  }

  // Log a la consola de Tauri (stderr) para depurar el flujo de reproducción.
  function dbg(m: string) {
    invoke("ui_log", { msg: `[picker] ${m}` }).catch(() => {});
  }

  const MAX_TRIES = 12;
  // Tope de fuentes inspeccionadas con ffprobe por intento de reproducción:
  // cada inspección cuesta resolver el magnet + leer el header (~5-15s).
  const MAX_PROBES = 4;
  // Torrents que se intentan bajar en local antes de rendirse. Cada intento
  // fallido cuesta el timeout de metadata del backend, así que son pocos. Sin
  // debrid la descarga local es la única vía, no un plan B: ahí vale insistir.
  const MAX_TORRENT_TRIES = 2;
  const MAX_TORRENT_TRIES_SOLO = 4;

  // ¿La pista está en el idioma del contenido (el de la app)? Es el audio que
  // busca "Doblado". Código ISO o, de respaldo, el título ("Latino", "Dublado"…).
  function delContenido(t: ProbeTrack): boolean {
    return pistaDelIdioma(t, idiomaContenido());
  }

  // El idioma que tiene que traer la fuente, en audio o subtítulos: el de los
  // subtítulos en Configuración, español si están apagados.
  function idiomaProbe() {
    const id = idiomaSubs();
    return { id, texto: nombreIdioma(id) };
  }
  function esDelIdioma(t: ProbeTrack): boolean {
    return pistaDelIdioma(t, idiomaSubs());
  }

  // ffprobe una vez por URL: el filtro de español y la TV preguntan lo mismo.
  const probeCache = new Map<string, Promise<ProbeTrack[]>>();
  function probeTracks(url: string): Promise<ProbeTrack[]> {
    let p = probeCache.get(url);
    if (!p) {
      p = invoke<ProbeTrack[]>("ffprobe_tracks", { url });
      probeCache.set(url, p);
    }
    return p;
  }

  // NIVEL 2: verdad del archivo ANTES de reproducir. ffprobe lee el header de
  // la URL resuelta (sin descargar) y dice qué pistas trae de verdad.
  // "unknown" = no se pudo inspeccionar (sin ffprobe, timeout) → no bloquear.
  async function probeEs(url: string): Promise<"audio" | "subs" | "none" | "unknown"> {
    try {
      const tracks = await probeTracks(url);
      if (!tracks.length) return "unknown";
      const audio = tracks.some((t) => t.kind === "audio" && esDelIdioma(t));
      const subs = tracks.some((t) => t.kind === "subtitle" && esDelIdioma(t));
      dbg(`probe: ${tracks.length} pistas, audioES=${audio} subsES=${subs}`);
      if (audio) return "audio";
      if (subs) return "subs";
      return "none";
    } catch (e) {
      dbg(`probe fail (no bloquea): ${String(e).slice(0, 60)}`);
      return "unknown";
    }
  }

  // Lanza mpv con una URL ya resuelta y deja el picker en estado "playing".
  // Con qué se recuerda la sincronía de subtítulos (sub_sync.rs): qué se ve,
  // de qué fuente y con qué preferencia de Configuración.
  function contextoSync(s: Src) {
    // Anime puede venir sin imdb (AniList/Kitsu) y sin temporada.
    const base = imdbId || clave || (kitsuId ? `kitsu:${kitsuId}` : "");
    const cap = episode != null;
    const temporada = season ?? 0;
    return {
      media: base ? (cap ? `${base}:${temporada}:${episode}` : base) : `t:${title}`,
      serie: base && cap ? `${base}:${temporada}` : "",
      fuente: s.info_hash || s.title || "",
      release: s.title || "",
      modo: config.syncModo,
      capituloAnterior: config.syncCapAnterior,
      auto: config.syncAuto,
    };
  }

  async function launch(url: string, s: Src, desdeSegundos?: number) {
    if (!vivo) return;
    resolvingMsg = "Abriendo reproductor…";
    resolvingDetalle = "";
    desdeLocal = !!s.local;
    // Contexto para el buscador de subtítulos global (SubsService).
    setNowPlaying(imdbId, title, season ?? null, episode ?? null, s.title || "", url);
    // Retomar donde quedó. 5 s de colchón: caer justo en el corte desorienta,
    // un poco de contexto previo hace que se retome la escena, no el frame.
    const base = desdeSegundos ?? desdeForzado ?? retomarSegundos;
    const desde = base > 5 ? Math.floor(base) - 5 : 0;
    if (desde > 0) dbg(`retomando en ${desde}s`);
    onLanzado?.();
    if (destinoTv) {
      await lanzarEnTv(url, s, desde);
      return;
    }
    await invoke("mpv_play", {
      url,
      title,
      startSecs: desde > 0 ? desde : null,
      sync: contextoSync(s),
    });
    enMpv = { url, s };
    void invoke("mpv_tv", { on: !!cast.tv }).catch(() => {});
    // Capítulo de un pack: el bar ofrece saltar a otro del mismo torrent.
    void invoke("mpv_capitulos", { on: kind !== "movie" && hayPack(clave) }).catch(() => {});
    avisarVecinos();
    // El archivo del disco no pasa por la red: no hay cache que vigilar.
    if (!s.local) {
      void iniciarVigilancia({
        desdeTorrent,
        sizeBytes: s.size_bytes,
        sinRendirse,
        onRendirse: (m) => void redNoDa(m, url, s),
      });
    }
    resolving = false;
    playing = true;
    playingDesde = Date.now();
    playingTitle = s.title;
    playingSrc = s;
    startMpvPoll();
    // Hardsub: el subtítulo está QUEMADO en la imagen. No hay pista que
    // seleccionar ni subtítulo externo que bajar — buscarlos solo gastaría
    // cuota de OpenSubtitles y podría superponer dos textos en pantalla.
    if (s.hardsub) {
      dbg(`hardsub ${s.hardsub}: sin selección de pistas ni subs externos`);
      return;
    }
    // Niveles 2-3: confirmar audio/subs REALES del archivo y elegir la
    // pista ES; si no existe, bajar subtítulos externos. No bloquea el play.
    void applyPreferredTracks();
  }

  // El capítulo pedido está en el pack que venía sonando: se abre del mismo
  // torrent (en RD, el que ya está en la cuenta; en local, el de la sesión).
  // Si no se puede, sigue la búsqueda normal.
  async function desdePack(): Promise<boolean> {
    const cap = capituloDelPack(clave, season ?? null, episode ?? null);
    if (!cap) return false;
    const s = cap.src;
    dbg(`capítulo del pack (${cap.via}): ${s.filename}`);
    loading = false;
    const mio = ++intento;
    try {
      if (cap.via === "rd" && rdLinked && s.magnet) {
        resolving = true;
        resolvingMsg = "Abriendo el capítulo del mismo pack…";
        const r = await invoke<Resuelto>("rd_resolver", {
          magnet: s.magnet,
          pista: pistaDe(s, season ?? null, episode ?? null),
        });
        recordarPack(clave, season ?? null, s, "rd", r.pack);
        // Esc mientras RD resolvía: no se abre (load sigue a la lista).
        if (!vivo || mio !== intento) throw new Error("cancelado por el usuario");
        await launch(r.url, s);
        return true;
      }
      if (cap.via === "local" && config.torrentLocal && s.magnet) {
        if (await playViaTorrent(s)) return true;
      }
    } catch (e) {
      dbg(`el pack no dio: ${String(e).slice(0, 80)}`);
    }
    resolving = false;
    torrenting = false;
    error = "";
    loading = true;
    // Saltando de capítulo desde el reproductor, el anterior sigue en
    // pantalla (pausado) y taparía la búsqueda: se cierra.
    if (await invoke<boolean>("mpv_running").catch(() => false)) {
      soltandoVideo = true;
      await invoke("mpv_stop").catch(() => {});
    }
    return false;
  }

  // Manda la fuente a la TV en vez de a mpv. Tira un error "TV_…" cuando esta
  // versión no le sirve a la TV, para que playFrom pruebe la siguiente:
  //   TV_INCOMPATIBLE  ya se sabe (aprendido) que la TV no puede con esto
  //   TV_FALLA         la TV lo rechazó ahora (y se aprende)
  //   TV_RED           la TV no está o no alcanza a Kütral: cortar la búsqueda
  //   TV_CORTADO       el usuario canceló o alguien tomó la TV
  //
  // `como`: lo que traía el reproductor al pasar a la TV (audio en el orden
  // del archivo, subtítulo puesto y su corrimiento). Sin eso, el audio sale de
  // la preferencia de Configuración y los subtítulos se buscan solos.
  async function lanzarEnTv(
    url: string,
    s: Src,
    desde: number,
    como?: { audio: number; subs?: string | null; desfase: number },
  ) {
    castCancel = false;
    const tv = await esperarTv();
    castTvNombre = tv.nombre;
    resolvingMsg = `Revisando si ${tv.nombre} puede con esta versión… 🔎`;
    const tracks = await probeTracks(url).catch(() => [] as ProbeTrack[]);
    const audioN = como?.audio ?? audioPreferido(tracks);
    dbg(
      `TV: audio ${audioN} de ${tracks.filter((t) => t.kind === "audio").length}` +
        `${audioN > 1 ? " (pasa por el PC)" : ""}, desde ${desde}s`,
    );
    const r = rasgosDe(tracks, audioN);
    if (r) {
      const ev = evaluar(tv, r);
      if (!ev.apto) {
        s._tv = ev.motivo; // badge en la lista
        throw new Error(`TV_INCOMPATIBLE: ${ev.motivo}`);
      }
    }
    // Los subs embebidos no se pueden prender en la TV: externos si hacen
    // falta (o el que venía puesto en el reproductor).
    const audio = audioQueSuena(tracks, audioN);
    const conSubs =
      !s.hardsub &&
      config.subsLang !== "off" &&
      (config.subMode === "sub" || !(audio && delContenido(audio)));
    let subs: string | null = como?.subs ?? null;
    if (como?.subs === undefined && conSubs) {
      resolvingMsg = "Buscando subtítulos… 💬";
      subs = (await buscarSubUrl()).url || null;
    }
    if (castCancel) throw new Error("TV_CORTADO: cancelado");
    resolvingMsg = `Enviando a ${tv.nombre}… 📺`;
    const envio = {
      tv,
      url,
      titulo: title,
      subtitulo: s.title || null,
      imagen: backdrop,
      subsIdioma: config.subsLang || "es",
      archivo: archivoTorrent || null,
      audio: audioN,
    };
    const desfase = subs ? (como?.desfase ?? 0) : 0;
    try {
      vigilarVentana();
      const audioOk = await invoke<boolean>("cast_play", { ...envio, desde, subs, subsDesfase: desfase });
      if (!audioOk) {
        notify(
          "info",
          "La TV suena con el primer audio",
          "Esta versión no deja elegir la pista de audio en la TV.",
        );
      }
    } catch (e) {
      const m = String(e);
      if (m.includes("LOAD_FAILED") && r) {
        const culpa = aprenderFalla(tv.id, r);
        dbg(`TV rechazó el LOAD → aprendido: ${culpa}`);
        throw new Error(`TV_FALLA: ${culpa}`);
      }
      throw new Error(`TV_RED: ${m}`);
    }
    const res = await vigilarArranque(desde);
    registrarTv(`arranque en la TV: ${res}`);
    dbg(`TV arranque: ${res} (${r ? `${r.video} + ${r.audio}` : "sin probe"})`);
    if (res === "ok") {
      castSrc = s;
      seguirEnTv({ tvId: tv.id, rasgos: r, ctx: contextoActual(), desde });
      resolving = false;
      castEnvio = envio;
      castAudio = audioN;
      castDesfase = desfase;
      castTracks = tracks;
      castSubs = subs;
      menuTv = null;
      syncPendiente = null;
      subsTv = null;
      subsTvActual = subs ? "automáticos" : "";
      tvTermino = null;
      tvVista = false;
      tvPos = desde;
      tvDur = 0;
      casting = true;
      castFoco = 0;
      playingTitle = s.title;
      return;
    }
    if (res === "error") {
      await invoke("cast_soltar").catch(() => {});
      if (r) {
        const culpa = aprenderFalla(tv.id, r);
        s._tv = `tu TV no pudo con ${culpa}`;
        notify(
          "info",
          `${tv.nombre} no pudo con esta versión`,
          `Aprendido: no reproduce ${culpa}. La próxima vez Kütral la salta sola.`,
        );
        throw new Error(`TV_FALLA: ${culpa}`);
      }
      throw new Error("TV_FALLA: la TV no pudo abrir el video");
    }
    if (res === "tiempo") {
      // Tardó demasiado: puede ser la red, no el formato. No se aprende nada.
      await castDetener("la TV no arrancó a tiempo").catch(() => {});
      throw new Error("TV_FALLA: la TV no arrancó a tiempo");
    }
    await invoke("cast_soltar").catch(() => {});
    if (res === "red") {
      throw new Error(
        `TV_RED: ${tv.nombre} no alcanza a Kütral. Revisa el firewall en Configuración → Transmitir a la TV.`,
      );
    }
    throw new Error("TV_CORTADO: se interrumpió");
  }

  // La TV elegida, esperándola un rato: es común mandar a la TV y recién
  // después prenderla. Esc (castCancel) corta la espera.
  async function esperarTv(): Promise<CastTv> {
    const t0 = Date.now();
    for (let intento = 1; ; intento++) {
      try {
        return await tvLista();
      } catch (e) {
        const m = e instanceof Error ? e.message : String(e);
        if (castCancel) throw new Error("TV_CORTADO: cancelado");
        if (!cast.tv || Date.now() - t0 > 75_000) throw new Error(`TV_RED: ${m}`);
        resolvingMsg = `${cast.tv.nombre} no contesta. ¿Está encendida? Reintentando (${intento})… 📺`;
        for (let i = 0; i < 8 && !castCancel; i++) await sleep(500);
      }
    }
  }

  // Audio para la TV cuando no viene del reproductor: el doblaje en español
  // si Configuración pide doblado (lo mismo que elige mpv), si no la primera.
  function audioPreferido(tracks: ProbeTrack[]): number {
    if (config.subMode !== "dub") return 1;
    // En español, la variante de la app (latino en Chile) aunque venga después.
    const i = mejorAudio(tracks.filter((t) => t.kind === "audio"), idiomaContenido(), varianteEs());
    return i >= 0 ? i + 1 : 1;
  }

  // ---- Pasar a la TV (desde el bar del reproductor) ----

  // Lo que cambia en la TV respecto de verlo aquí.
  function avisosTv(info: ParaTv, s: Src): string[] {
    const v = ["Cambiar el audio o correr los subtítulos recarga el video en el mismo minuto: tarda unos segundos."];
    if (info.sub_imagen) {
      v.push("Los subtítulos que trae el archivo son imágenes y la TV no los muestra: baja otros en Subtítulos antes de pasar, o Kütral buscará unos.");
    } else if (info.sub_interno) {
      v.push("Los subtítulos que trae el archivo no pasan a la TV: Kütral buscará unos descargables.");
    }
    const codec = info.audio_codec.toLowerCase();
    if (cast.tv?.tipo === "cast" && (codec.startsWith("dts") || codec === "truehd")) {
      v.push(`Este audio (${nombreAudio(codec)}) puede no sonar en la TV. Si no se oye, elige otro en Audio antes de pasar.`);
    }
    if (info.audio > 1 || s.local || desdeTorrent || cast.tv?.tipo === "dlna") {
      v.push("El video pasa por este equipo: déjalo prendido mientras lo ves.");
    }
    return v;
  }

  async function pasarATv() {
    if (!enMpv || !cast.tv || aTv || casting) return;
    const info = await invoke<ParaTv>("mpv_para_tv").catch(() => null);
    if (!info) return;
    // Antes de suspender: el "mpv:state"=false de la suspensión cerraría el
    // selector (y con él esta pantalla) si no supiera que es para la TV.
    aTv = { info, avisos: avisosTv(info, enMpv.s) };
    aTvFoco = 0;
    await invoke("mpv_suspend").catch(() => {});
  }

  async function aTvAccion(id: "transmitir" | "aqui") {
    const p = aTv;
    if (!p || !enMpv || aTvBuscando) return;
    if (id === "aqui") {
      aTv = null;
      await invoke("mpv_resume").catch(() => {});
      return;
    }
    const { url, s } = enMpv;
    const { info } = p;
    aTvBuscando = true;
    resolvingMsg = `Buscando ${cast.tv?.nombre ?? "la TV"}… 📺`;
    try {
      await lanzarEnTv(url, s, Math.max(0, Math.floor(info.pos) - 2), {
        audio: info.audio > 0 ? info.audio : 1,
        // Externo puesto: ese mismo. Interno: que busque uno. Ninguno: sin.
        subs: info.sub_archivo || (info.sub_interno ? undefined : null),
        desfase: info.sub_desfase,
      });
      // Ya suena en la TV: el reproductor de aquí se cierra sin volver al menú.
      aTv = null;
      enMpv = null;
      playing = false;
      stopMpvPoll();
      detenerVigilancia();
      soltandoVideo = true;
      await invoke("mpv_stop").catch(() => {});
    } catch (e) {
      const m = String(e instanceof Error ? e.message : e).replace(/^TV_\w+: /, "");
      if (aTv) aTv = { ...aTv, avisos: [`No se pudo: ${m}`, ...aTv.avisos.filter((a) => !a.startsWith("No se pudo"))] };
    } finally {
      aTvBuscando = false;
    }
  }

  $effect(() => {
    let un: UnlistenFn | undefined;
    void listen("player:a-tv", () => void pasarATv()).then((u) => (un = u));
    return () => {
      if (un) un();
      void invoke("mpv_tv", { on: false }).catch(() => {});
    };
  });

  // Espera a que la TV arranque de verdad (el tiempo avanza) o avise que no
  // puede. Con 4K en wifi la carga inicial puede tardar bastante.
  async function vigilarArranque(
    desde: number,
  ): Promise<"ok" | "error" | "red" | "tiempo" | "cortado"> {
    const t0 = Date.now();
    // Mientras la TV diga que está cargando, se le tiene paciencia: saltar al
    // minuto 76 de un MKV por wifi tarda. Si nunca dio señales, a los 45 s.
    const ESPERA_MUDA = 45_000;
    const ESPERA_CARGANDO = 120_000;
    let cargando = false;
    // Primer minuto visto en PLAYING: arrancó cuando avanza, venga de donde
    // venga (la TV puede caer un poco antes de `desde`, en un keyframe).
    let pos0: number | null = null;
    let ultimoLog = 0;
    while (Date.now() - t0 < (cargando ? ESPERA_CARGANDO : ESPERA_MUDA)) {
      if (castCancel) {
        await castDetener("Esc/Backspace mientras la TV cargaba (castCancel)").catch(() => {});
        return "cortado";
      }
      await sleep(1000);
      const st = await invoke<CastStatus>("cast_status").catch(() => null);
      if (!st) continue;
      if (Date.now() - ultimoLog > 5000) {
        ultimoLog = Date.now();
        const m = `TV arrancando: ${st.estado} pos=${Math.round(st.pos)} (desde ${desde}) ${Math.round((Date.now() - t0) / 1000)}s`;
        dbg(m);
        registrarTv(m);
      }
      if (st.estado === "LOADING" || st.estado === "BUFFERING") {
        cargando = true;
        resolvingMsg = `${castTvNombre} está cargando el video… 📺`;
      }
      if (st.estado === "PLAYING") {
        cargando = true;
        if (pos0 === null) pos0 = st.pos;
        if (st.pos >= desde + 2 || st.pos - pos0 >= 2) return "ok";
      }
      // Alguien la pausó con el control de la TV: ya había arrancado.
      if (st.estado === "PAUSED" && st.pos > desde) return "ok";
      if (st.estado === "IDLE" && st.motivo === "ERROR") return "error";
      if (st.estado === "IDLE" && st.motivo === "SIN_ACCESO") return "red";
      if (st.estado === "SIN_APP") return "cortado";
      if (st.estado === "IDLE" && st.motivo && st.motivo !== "ERROR") return "cortado";
    }
    return "tiempo";
  }

  // ---- Controles con la película en la TV ----

  const audiosTv = $derived(castTracks.filter((t) => t.kind === "audio"));

  type CastBtn = { id: string; label: string };
  const castBtns = $derived<CastBtn[]>(
    tvTermino != null
      ? [
          { id: "aqui", label: `💻 Seguir aquí desde ${fmtTiempo(tvTermino)}` },
          { id: "volver", label: "↩ Volver" },
        ]
      : subsTv != null
      ? [
          { id: "sub:off", label: "🚫 Sin subtítulos" },
          ...subsTv.map((o, i) => ({ id: `sub:${i}`, label: o.label })),
          { id: "sub:volver", label: "↩ Volver" },
        ]
      : menuTv === "audio"
      ? [
          ...audiosTv.map((a, i) => ({
            id: `aud:${i + 1}`,
            label: `${i + 1 === castAudio ? "● " : ""}${etiquetaAudio(a, i)}`,
          })),
          { id: "menu:volver", label: "↩ Volver" },
        ]
      : menuTv === "sync"
      ? [
          { id: "sync:-1", label: "⏪ Antes 1 s" },
          { id: "sync:-0.25", label: "◀ Antes 0,25 s" },
          { id: "sync:0.25", label: "▶ Después 0,25 s" },
          { id: "sync:1", label: "⏩ Después 1 s" },
          { id: "sync:0", label: "↺ Sin corrimiento" },
          { id: "menu:volver", label: "↩ Volver" },
        ]
      : [
          { id: "pausa", label: cast.estado?.estado === "PAUSED" ? "▶ Seguir" : "⏸ Pausa" },
          { id: "atras", label: "⏪ 30 s" },
          { id: "adelante", label: "⏩ 30 s" },
          { id: "vol-", label: "🔉 Bajar volumen" },
          { id: "vol+", label: "🔊 Subir volumen" },
          ...(audiosTv.length > 1 ? [{ id: "audio", label: "🎧 Audio" }] : []),
          { id: "subs", label: buscandoSubsTv ? "💬 Buscando…" : "💬 Subtítulos" },
          ...(castSubs ? [{ id: "sync", label: "⏱ Sincronía" }] : []),
          { id: "mudo", label: "🔇 No se oye" },
          { id: "ciego", label: "🚫 No se ve" },
          { id: "aqui", label: "💻 Seguir aquí" },
          { id: "detener", label: "⏹ Detener" },
          { id: "navegar", label: "↩ Seguir navegando" },
        ],
  );

  // "Latino · E-AC3 5.1" / "Pista 2 · AAC". Sin idioma ni título, el número.
  function etiquetaAudio(a: ProbeTrack, i: number): string {
    const nombre = [a.lang && a.lang !== "und" ? a.lang.toUpperCase() : "", a.title]
      .filter(Boolean)
      .join(" — ");
    return `${nombre || `Pista ${i + 1}`} · ${nombreAudio(a.codec)}`;
  }

  // Vuelve a cargar lo mismo en la TV, en el mismo minuto, con otro audio,
  // subtítulo o corrimiento (la TV no deja cambiarlos en caliente: guarda el
  // subtítulo del principio y solo toca la primera pista de audio).
  async function recargarTv(
    cambio: { audio?: number; subs?: string | null; desfase?: number },
    titulo: string,
  ): Promise<boolean> {
    if (!castEnvio) return false;
    const audio = cambio.audio ?? castAudio;
    const subs = cambio.subs !== undefined ? cambio.subs : castSubs;
    const desfase = cambio.desfase ?? castDesfase;
    const desde = Math.max(0, Math.floor(cast.estado?.pos ?? tvPos) - 3);
    darGracia(45_000);
    try {
      const audioOk = await invoke<boolean>("cast_play", {
        ...castEnvio,
        audio,
        desde,
        subs,
        subsDesfase: subs ? desfase : 0,
      });
      castEnvio = { ...castEnvio, audio };
      if (audio !== castAudio) cambiarRasgos(rasgosDe(castTracks, audio), desde);
      castAudio = audio;
      castSubs = subs;
      castDesfase = desfase;
      notify(
        "info",
        titulo,
        audioOk ? "La TV retoma en el mismo minuto." : "Esta versión no deja elegir el audio en la TV: suena el primero.",
      );
      return true;
    } catch (e) {
      notify("warn", "La TV no aceptó el cambio", String(e));
      return false;
    }
  }

  function corrimientoTxt(s: number): string {
    if (Math.abs(s) < 0.001) return "sin corrimiento";
    const v = Math.abs(s).toFixed(2).replace(".", ",");
    return s > 0 ? `${v} s después` : `${v} s antes`;
  }

  // Cada toque suma; se manda a la TV cuando se deja de tocar (una recarga,
  // no una por toque).
  function correrSubs(d: number) {
    const base = syncPendiente ?? castDesfase;
    syncPendiente = d === 0 ? 0 : Math.round((base + d) * 100) / 100;
    if (syncTimer) clearTimeout(syncTimer);
    syncTimer = setTimeout(() => {
      syncTimer = null;
      const v = syncPendiente;
      syncPendiente = null;
      if (v == null || v === castDesfase) return;
      void recargarTv({ desfase: v }, `Subtítulos: ${corrimientoTxt(v)}`);
    }, 1500);
  }

  async function volumenTv(d: number) {
    const st = cast.estado;
    if (!st) return;
    const v = Math.max(0, Math.min(1, Math.round((st.volumen + d) * 10) / 10));
    if (st.silencio) await castControl("silencio", 0);
    await castControl("volumen", v);
    cast.estado = { ...st, volumen: v, silencio: false };
  }

  function saltarConBarra(e: MouseEvent) {
    const st = cast.estado;
    if (!st || !(st.duracion > 0)) return;
    const r = (e.currentTarget as HTMLElement).getBoundingClientRect();
    const f = Math.max(0, Math.min(1, (e.clientX - r.left) / r.width));
    void castControl("saltar", Math.floor(f * st.duracion));
  }

  // Seguimiento de la TV mientras está en pantalla: si deja de reportar (la
  // cortaron desde la TV) se pasa a "terminó" en vez de quedar en "Cargando…".
  $effect(() => {
    if (!casting || tvTermino != null) return;
    const st = cast.estado;
    if (st) {
      tvVista = true;
      if (st.pos > 0) tvPos = st.pos;
      if (st.duracion > 0) tvDur = st.duracion;
      return;
    }
    if (!tvVista) return;
    // Llegó al final: nada que seguir aquí.
    if (tvDur > 0 && tvPos >= tvDur - 90) {
      casting = false;
      onClose();
      return;
    }
    tvTermino = tvPos;
    castFoco = 0;
  });

  // Lista de subtítulos para lo que está en la TV (del capítulo, si es serie).
  async function abrirSubsTv() {
    if (buscandoSubsTv) return;
    if (!imdbId) {
      notify("info", "Sin subtítulos", "Este título no tiene con qué buscarlos.");
      return;
    }
    buscandoSubsTv = true;
    try {
      const opts = await buscarSubtitulos(imdbId, { season, episode }, {
        release: player.nowPlaying.release,
        videoUrl: player.nowPlaying.videoUrl,
      });
      subsTv = opts;
      castFoco = 0;
      if (!opts.length) notify("info", "Sin alternativas", "No se encontraron subtítulos; solo puedes apagarlos.");
    } finally {
      buscandoSubsTv = false;
    }
  }

  // Recarga el video en la TV en el mismo minuto con otro subtítulo (o sin).
  async function elegirSubTv(id: string) {
    const opts = subsTv;
    subsTv = null;
    castFoco = 0;
    if (id === "sub:volver" || !opts || !castEnvio) return;
    const o = id === "sub:off" ? null : opts[Number(id.slice(4))];
    let subs: string | null = null;
    try {
      if (o) subs = await enlaceSub(o);
    } catch (e) {
      notify("warn", "No se pudo bajar el subtítulo", String(e));
      return;
    }
    // Otro subtítulo viene con su propio tiempo: el corrimiento vuelve a 0.
    if (await recargarTv({ subs, desfase: 0 }, o ? "Subtítulos cambiados" : "Subtítulos apagados")) {
      subsTvActual = o ? o.label : "";
    }
  }

  // Corta la TV y abre la misma versión en este equipo, desde donde iba.
  async function seguirAqui() {
    const pos = tvTermino ?? cast.estado?.pos ?? tvPos;
    const src = castSrc;
    const seguiaEnTv = tvTermino == null;
    // casting en false ANTES de detener: si no, el seguimiento de arriba vería
    // la TV apagarse y lo tomaría por un corte desde la TV.
    casting = false;
    tvTermino = null;
    castSrc = null;
    if (seguiaEnTv) await castDetener("Seguir aquí").catch(() => {});
    destinoTv = false;
    const idx = src ? view.indexOf(src) : -1;
    desdeForzado = pos;
    try {
      await playFrom(idx >= 0 ? idx : focusIdx);
    } finally {
      desdeForzado = null;
    }
  }

  async function castAccion(id: string) {
    if (id.startsWith("sub:")) return void elegirSubTv(id);
    if (id === "menu:volver") {
      menuTv = null;
      castFoco = 0;
      return;
    }
    if (id.startsWith("aud:")) {
      const n = Number(id.slice(4));
      menuTv = null;
      castFoco = 0;
      if (n !== castAudio) void recargarTv({ audio: n }, `Audio: ${etiquetaAudio(audiosTv[n - 1], n - 1)}`);
      return;
    }
    if (id.startsWith("sync:")) return correrSubs(Number(id.slice(5)));
    try {
      switch (id) {
        case "audio":
          menuTv = "audio";
          castFoco = Math.max(0, castAudio - 1);
          break;
        case "sync":
          menuTv = "sync";
          castFoco = 0;
          break;
        case "vol-":
          await volumenTv(-0.1);
          break;
        case "vol+":
          await volumenTv(0.1);
          break;
        case "subs":
          await abrirSubsTv();
          break;
        case "pausa":
          await castControl(cast.estado?.estado === "PAUSED" ? "seguir" : "pausa");
          break;
        case "atras":
          await castSaltar(-30);
          break;
        case "adelante":
          await castSaltar(30);
          break;
        case "mudo":
          await noFunciona("audio");
          break;
        case "ciego":
          await noFunciona("video");
          break;
        case "aqui":
          await seguirAqui();
          break;
        case "detener":
          casting = false;
          await castDetener("botón Detener de los controles").catch(() => {});
          onClose();
          break;
        case "volver":
          casting = false;
          tvTermino = null;
          onClose();
          break;
        case "navegar":
          // La película sigue en la TV; la pastilla de abajo la controla.
          onClose();
          break;
      }
    } catch (e) {
      notify("warn", "La TV no respondió", String(e));
    }
  }

  // "No se oye" (anda el video, no el audio) o "No se ve" (suena, pero sin
  // imagen): la TV no decodifica ESA pista. Se aprende (sin ambigüedad, a
  // diferencia de un rechazo) y se sigue con la próxima versión desde el
  // mismo minuto.
  async function noFunciona(que: "audio" | "video") {
    const act = rasgosActuales();
    const pos = cast.estado?.pos ?? 0;
    const motivo = act?.rasgos
      ? que === "audio"
        ? `tu TV no reproduce audio ${nombreAudio(act.rasgos.audio)}`
        : `tu TV no reproduce video ${nombreVideo(act.rasgos.video)}`
      : que === "audio"
        ? "sin sonido en tu TV"
        : "sin imagen en tu TV";
    if (act?.rasgos) {
      if (que === "audio") aprenderMudo(act.tvId, act.rasgos);
      else aprenderCiego(act.tvId, act.rasgos);
      notify(
        "info",
        "Aprendido",
        `${castTvNombre} no reproduce ${que} ${
          que === "audio" ? nombreAudio(act.rasgos.audio) : nombreVideo(act.rasgos.video)
        }. Buscando otra versión…`,
      );
    }
    casting = false;
    await castDetener("No se oye / No se ve").catch(() => {});
    if (castSrc) {
      castSrc._tv = motivo;
      descartar(castSrc);
    }
    const sig = castSrc ? view.indexOf(castSrc) + 1 : focusIdx + 1;
    castSrc = null;
    desdeForzado = pos;
    try {
      await playFrom(Math.max(0, sig));
    } finally {
      desdeForzado = null;
    }
  }

  // Con los controles en pantalla la pastilla global sobra.
  $effect(() => {
    cast.controlesAbiertos = casting;
    return () => {
      cast.controlesAbiertos = false;
    };
  });

  function toggleDestino() {
    if (!cast.tv) {
      notify("info", "Sin TV elegida", "Busca tu TV en Configuración → Transmitir a la TV.");
      return;
    }
    destinoTv = !destinoTv;
  }

  // Intenta reproducir desde `startIdx`, saltando fuentes que fallan
  // (bloqueadas por DMCA 451, sin video, timeout). Reproduce la primera que
  // resuelva. Así un release bloqueado en el debrid no rompe la experiencia.
  // Con config.verifyEsTracks: además INSPECCIONA las pistas reales (ffprobe)
  // y salta las fuentes sin español embebido; si ninguna de las inspeccionadas
  // trae, reproduce la mejor igual (los subs externos siguen de respaldo).
  // Capítulo para las marcas de RD ("" en películas): un pack puede no traer
  // un capítulo y sí el siguiente.
  const capRd = $derived(season != null && episode != null ? `T${season}E${episode}` : "");

  // Copia en hosters: Real-Debrid la convierte en URL directa. Son el mismo
  // archivo en distintos sitios, así que se prueban en orden hasta que uno
  // abra (un hoster con el archivo caído no descarta la fuente).
  async function abrirHoster(links: string[]): Promise<string> {
    let ultimo = "";
    for (const link of links) {
      try {
        const url = await invoke<string>("rd_unrestrict", { link });
        dbg(`hoster OK: ${new URL(link).hostname}`);
        return url;
      } catch (e) {
        ultimo = String(e);
        dbg(`hoster falló (${link.split("/")[2]}): ${ultimo}`);
      }
    }
    throw new Error(`Ningún hoster abrió en Real-Debrid: ${ultimo}`);
  }

  // Hash de la fuente: el del scraper o, si no vino, el del magnet.
  function hashDe(s: Src): string | null {
    return s.info_hash || /btih:([0-9a-z]{40})/i.exec(s.magnet || "")?.[1] || null;
  }

  // Lo que RD ya no pudo abrir de esta fuente (solo cuenta si se resuelve por RD).
  function marcaRd(s: Src): FallaRd | null {
    return rdLinked && s.magnet && !s.url ? fallaRd(hashDe(s), capRd) : null;
  }

  // `elegida`: el usuario tocó ESTA fuente (no es el autoplay ni el paso a la
  // siguiente). Si RD ya no pudo con ella, se le pregunta en vez de saltarla.
  async function playFrom(startIdx: number, elegida = false) {
    dbg(`playFrom start=${startIdx} n=${view.length} fam=${famFilter} rd=${rdLinked} local=${config.torrentLocal} verify=${config.verifyEsTracks}`);
    // Sin debrid quedan dos vías: las fuentes que ya traen URL directa (web
    // tipo jkanime) y la descarga local. Sin ninguna de las dos no hay nada
    // que intentar.
    if (!rdLinked && !config.torrentLocal && !view.some((s) => s.url)) {
      error =
        'Sin debrid y sin descarga local no hay forma de verla. ' +
        'Activa "Descarga local" en Configuración o vincula Real-Debrid.';
      return;
    }
    // Un intento nuevo invalida el anterior (Esc y luego otra fuente): el
    // viejo no debe lanzar ni reordenar la lista mientras este la recorre.
    const mio = ++intento;
    const vigente = () => vivo && mio === intento;
    resolving = true;
    resolvingDetalle = "";
    error = "";
    avisoLista = "";
    desdeTorrent = false;
    let blocked = 0;
    let tried = 0;
    let probes = 0;
    let sinEs = 0;
    // Saltadas porque RD ya no pudo con ellas antes (rdFallas).
    let marcadas = 0;
    let lastErr = "";
    // Cuántas se van a intentar de verdad (playFrom se rinde a las MAX_TRIES).
    const tope = Math.max(1, Math.min(MAX_TRIES, view.length - startIdx));
    // TV: versiones que ya se sabe que no le sirven, y las que rechazó ahora.
    // Mejor fuente que resolvió pero NO trae español: respaldo si ninguna trae.
    let fallback: { url: string; s: Src; archivos: ArchivoPack[] } | null = null;
    // Candidatas a bajar en local: las que el debrid rechazó (el 451 es
    // cumplimiento legal de RD, no falta de seeds, así que suelen bajarse sin
    // problema) y, sin debrid vinculado, todas las que traen magnet.
    const rechazadas: Src[] = [];

    for (let i = startIdx; i < view.length && tried < MAX_TRIES; i++) {
      if (!vigente()) return;
      const s = view[i];
      // La que el usuario tocó: se reproduce esa, traiga o no el idioma de
      // Configuración (los subtítulos externos cubren), y si no abre no se
      // salta sola a otra. Para eso eligió a mano.
      const laElegida = elegida && i === startIdx;
      if (!s.magnet && !s.url && !s.links?.length) { dbg(`#${i} SKIP (sin magnet ni url)`); continue; }
      // La que ya baja en este equipo: del torrent de la sesión, sin debrid.
      if (s.local && !s.url) {
        if (await playViaTorrent(s)) return;
        if (torrentCancel) return;
        if (laElegida) {
          resolving = false;
          agrupar();
          error = error || "Esa fuente no abrió. Elige otra de la lista.";
          return;
        }
        error = "";
        continue;
      }
      // Sin debrid no hay a quién pedirle que resuelva el magnet: la fuente
      // pasa directo a la lista de descarga local, sin gastar un intento.
      if (!rdLinked && !s.url) {
        if (s.magnet) rechazadas.push(s);
        dbg(`#${i} -> local (magnet sin debrid)`);
        continue;
      }
      const marca = marcaRd(s);
      if (marca) {
        if (laElegida) {
          resolving = false;
          // Está en el grupo de "se ven por torrent": un DMCA no se levanta y
          // lo que RD no tenía en caché tampoco va a estar, así que va derecho.
          if (s.magnet && (marca.tipo === "dmca" || marca.tipo === "sin_cache")) {
            await verPorTorrent(i, s);
            return;
          }
          avisoRd = { i, s, falla: marca };
          avisoRdFoco = 0;
          return;
        }
        // Sigue siendo candidata a bajarse en local: lo que falló es RD.
        if (s.magnet) rechazadas.push(s);
        marcadas++;
        dbg(`#${i} SKIP (RD ya no pudo: ${marca.corto})`);
        continue;
      }
      dbg(`#${i} intento url=${!!s.url} magnet=${!!s.magnet} ${(s.title || "").slice(0, 40)}`);
      tried++;
      focusIdx = i;
      resolvingDetalle = [QLABEL[s.quality], s.source].filter(Boolean).join(" · ");
      resolvingMsg =
        `Probando fuente ${tried} de ${tope}${s.rd_cached ? " ⚡" : ""}…` +
        (blocked ? ` (${blocked} bloqueada${blocked > 1 ? "s" : ""})` : "") +
        (sinEs ? ` (${sinEs} sin español)` : "");
      try {
        // URL pre-resuelta (Torrentio+RD, método Kodi) → directo a mpv, sin
        // addMagnet del cliente (evita el 451 de RD). Si no, resuelve el magnet.
        let url = s.url;
        // Capítulos del torrent si es un pack: el siguiente sale de ahí.
        let archivos: ArchivoPack[] = [];
        if (!url && s.links?.length) {
          url = await abrirHoster(s.links);
        } else if (!url) {
          const r = await invoke<Resuelto>("rd_resolver", {
            magnet: s.magnet,
            pista: pistaDe(s, season ?? null, episode ?? null),
          });
          url = r.url;
          archivos = r.pack;
          olvidarFallaRd(hashDe(s), capRd);
          anotarOkRd(hashDe(s));
        }

        // Verificación de español real (activable en Configuración).
        // El hardsub no expone pistas ES (está quemado en la imagen): ffprobe
        // diría "none" y la saltaríamos justo por traer el español que
        // buscábamos. Se verifica solo lo que tiene pistas de verdad.
        // Lo ya revisado otra vez (idiomaFuentes.ts) no se vuelve a revisar.
        const sabido = s._es != null && s._es !== "unknown";
        if (config.verifyEsTracks && !laElegida && !s.hardsub && !sabido && probes < MAX_PROBES) {
          probes++;
          resolvingMsg = `Inspeccionando pistas de la fuente ${i + 1}… 🔎`;
          await revisarIdioma(url, s);
        }
        if (!vigente()) return;
        if (config.verifyEsTracks && !laElegida && !s.hardsub && s._es === "none") {
          sinEs++;
          if (!fallback) fallback = { url, s, archivos };
          dbg(`#${i} sin español embebido${sabido ? " (ya revisada)" : ""} → siguiente`);
          continue;
        }
        recordarPack(clave, season ?? null, s, "rd", archivos);
        if (await ofrecerOpciones(url, s, elegida, sinEs)) return;
        if (!vigente()) return;
        await launch(url, s);
        return;
      } catch (e) {
        if (!vigente()) return;
        lastErr = String(e);
        // La TV no está / no alcanza a Kütral / el usuario canceló: probar
        // más versiones no cambia nada.
        if (lastErr.includes("TV_RED") || lastErr.includes("TV_CORTADO")) {
          resolving = false;
          error = lastErr.includes("TV_RED")
            ? lastErr.replace(/^.*TV_RED:\s*/, "")
            : "";
          return;
        }
        // No le sirve a la TV: se para ahí y se avisa (ver pararPorTv).
        if (lastErr.includes("TV_INCOMPATIBLE") || lastErr.includes("TV_FALLA")) {
          pararPorTv(i, s, lastErr);
          return;
        }
        if (lastErr.includes("BLOQUEADO_DMCA")) blocked++;
        // Queda marcada en la lista (y no se vuelve a intentar sola).
        if (s.magnet && !s.url) {
          const f = anotarFallaRd(hashDe(s), capRd, lastErr);
          if (f) dbg(`#${i} RD no pudo: ${f.corto}`);
        }
        if (s.magnet) rechazadas.push(s);
        // La elegida a mano no abrió: de vuelta a la lista, sin probar otra
        // por su cuenta. Si RD la bloqueó queda en el grupo "por torrent" y
        // tocarla de nuevo la ve por ahí.
        if (laElegida && rdLinked) {
          resolving = false;
          agrupar();
          focusIdx = Math.max(0, view.indexOf(s));
          error = lastErr.includes("BLOQUEADO_DMCA")
            ? "Real-Debrid bloqueó esa fuente por derechos de autor. Tócala de nuevo para verla por torrent, o elige otra."
            : `Esa fuente no abrió en Real-Debrid. Elige otra de la lista. (${lastErr.slice(0, 120)})`;
          scrollFocused();
          return;
        }
        // Sin debrid: solo queda bajarla en local (abajo), ella sola.
        if (laElegida) break;
        // sigue con la próxima fuente
      }
    }

    if (!vigente()) return;

    // Nada con español embebido entre lo inspeccionado: reproducir la mejor
    // que SÍ resolvió. Los subtítulos externos (Wyzie/OpenSubtitles) cubren.
    if (fallback) {
      dbg(`sin ES embebido en ${sinEs} fuentes → fallback a la mejor`);
      try {
        recordarPack(clave, season ?? null, fallback.s, "rd", fallback.archivos);
        if (await ofrecerOpciones(fallback.url, fallback.s, elegida, sinEs)) return;
        if (!vigente()) return;
        await launch(fallback.url, fallback.s);
        avisoSinIdioma();
        return;
      } catch (e) {
        lastErr = String(e);
      }
    }
    if (!vigente()) return;

    dbg(`fin RD: tried=${tried} blocked=${blocked} sinEs=${sinEs} lastErr=${lastErr.slice(0, 60)}`);

    // Descarga local: con debrid es el plan B (nada pasó, pero el torrent
    // sigue vivo); sin debrid es la vía principal. Acá el orden que importa es
    // OTRO: con debrid mandaba la caché de RD, bajando en local manda cuánta
    // gente está compartiendo el archivo.
    let pesadas = 0;
    // Con debrid, ninguna abrió en RD: no se baja nada por cuenta propia. Se
    // vuelve a la lista con las de torrent agrupadas y la de más gente
    // compartiendo ya enfocada; un Enter y se ve mientras baja.
    if (rdLinked && rechazadas.length && !destinoTv) {
      resolving = false;
      agrupar();
      const mejor = [...rechazadas].sort((a, b) => (b.seeders || 0) - (a.seeders || 0))[0];
      const iMejor = view.indexOf(mejor);
      if (iMejor >= 0) focusIdx = iMejor;
      avisoLista =
        `Ninguna de las ${tried} fuentes que se probaron abrió en Real-Debrid` +
        (blocked ? ` (${blocked} bloqueada${blocked > 1 ? "s" : ""} por derechos de autor)` : "") +
        `. Elige una de abajo para verla por torrent: empieza apenas baja un trozo y sigue bajando mientras la ves.`;
      scrollFocused();
      return;
    }
    if (config.torrentLocal && rechazadas.length) {
      const aptas = rechazadas.filter((c) => {
        if (cabeEnLocal(c)) return true;
        pesadas++;
        return false;
      });
      const porSeeders = aptas.sort((a, b) => (b.seeders || 0) - (a.seeders || 0));
      // Sin debrid esta es la vía principal, así que se respeta la fuente que
      // el usuario marcó en la lista: va primero aunque otra tenga más seeds.
      const elegida = view[startIdx];
      const iSel = elegida ? porSeeders.indexOf(elegida) : -1;
      if (!rdLinked && iSel > 0) {
        porSeeders.splice(iSel, 1);
        porSeeders.unshift(elegida);
      }
      const tope = rdLinked ? MAX_TORRENT_TRIES : MAX_TORRENT_TRIES_SOLO;
      for (const cand of porSeeders.slice(0, tope)) {
        if (!vigente()) return;
        if (await playViaTorrent(cand)) return;
        if (torrentCancel) return; // el usuario canceló o lo mandó a la cola
      }
    }
    if (!vigente()) return;

    resolving = false;
    agrupar();
    if (error) return; // playViaTorrent ya dejó un mensaje más específico
    if (blocked > 0 && !config.torrentLocal) {
      error = `Ninguna fuente abrió: ${blocked} bloqueada(s) en Real-Debrid por derechos de autor. Activa "Descarga local" en Configuración para bajarlas igual, o prueba otra calidad.`;
    } else if (pesadas > 0) {
      // Sí había fuentes bajables, pero pasan el techo que puso el usuario.
      error =
        `Las ${pesadas} fuente(s) que quedan superan tu tope para descarga local ` +
        `(${QLABEL[config.torrentMaxQuality]} y ${config.torrentMaxGb} GB). ` +
        `Sube el tope en Configuración o busca una versión más liviana.`;
    } else if (blocked > 0) {
      error = `Ninguna fuente abrió: ${blocked} bloqueada(s) en Real-Debrid por derechos de autor y la descarga local tampoco pudo. Prueba "🔄 Rebuscar fuentes" u otra calidad.`;
    } else if (marcadas > 0 && tried === 0) {
      error =
        `Real-Debrid ya no pudo con ${marcadas === 1 ? "la fuente que queda" : `las ${marcadas} fuentes que quedan`} ` +
        "(están marcadas ⛔). Elige una para verla por torrent, o prueba \"🔄 Rebuscar fuentes\".";
    } else if (!rdLinked && rechazadas.length) {
      error =
        "La descarga local no pudo arrancar ninguna fuente. Casi siempre es falta de " +
        'gente compartiendo: prueba otra calidad o "🔄 Rebuscar fuentes".';
    } else {
      error = `No se pudo abrir ninguna fuente. ${lastErr}`;
    }
  }

  // ---- Idioma ya revisado -----------------------------------------------------

  // Lo que se revisó de cada versión otras veces: sale el chip en la lista y
  // no se vuelve a revisar (5-15 s cada una).
  function recordarIdiomas(lista: Src[] = sources) {
    for (const s of lista) {
      if (s.hardsub || s.local || s._es) continue;
      const v = veredictoGuardado(hashDe(s), capRd, idiomaSubs());
      if (v) s._es = v;
    }
  }

  async function revisarIdioma(url: string, s: Src) {
    const v = await probeEs(url);
    s._es = v; // badge en la lista ($state es reactivo profundo)
    guardarVeredicto(hashDe(s), capRd, idiomaSubs(), v);
  }

  // ---- Grupos y oferta de las bloqueadas ------------------------------------

  // Con debrid, la lista va en dos grupos: lo que abre (o puede abrir) en RD y
  // lo que RD ya no pudo, que se ve por torrent. Se reordena solo en momentos
  // fijos (al cargar, al volver a la lista): reordenar mientras playFrom
  // recorre la lista le correría los índices.
  //
  // Con el orden recomendado y `seccionar`, además: la mejor arriba como
  // "Recomendada", después las que traen lo que pediste y al final el resto.
  // Cada fila lleva su sección en `_sec` (los títulos de la lista salen de ahí).
  function agrupar(seccionar = true) {
    const no = rdLinked ? sources.filter((x) => marcaRd(x)) : [];
    const abren = no.length ? sources.filter((x) => !marcaRd(x)) : [...sources];
    for (const x of no) x._sec = abren.length ? "noabren" : undefined;
    if (!seccionar || orden !== "rec" || !abren.length) {
      for (const x of abren) x._sec = undefined;
      if (no.length) sources = [...abren, ...no];
      return;
    }
    const [mejor, ...resto] = abren;
    const tuyas = resto.filter(enTuIdioma);
    const otras = resto.filter((x) => !enTuIdioma(x));
    mejor._sec = "rec";
    for (const x of tuyas) x._sec = "idioma";
    for (const x of otras) x._sec = "otras";
    sources = [mejor, ...tuyas, ...otras, ...no];
  }

  // Las DMCA que se pueden ver por torrent, sin contar la que RD abrió.
  function bloqueadasDmca(sin: Src): Src[] {
    return view.filter((x) => x !== sin && x.magnet && marcaRd(x)?.tipo === "dmca");
  }

  // Hashes que el sondeo ya vio pasar en RD: volver a la lista y a Descubrir
  // no lo repite.
  const sondeadas = new Set<string>();
  const MAX_SONDEO = 15;

  // ¿Cuáles de las otras bloquea RD por DMCA? Sin esto solo se sabía de las
  // que se habían intentado, y la búsqueda se para en la primera que abre: la
  // oferta casi nunca salía. Las bloqueadas quedan anotadas en rdFallas (chip
  // y grupo "por torrent") igual que si se hubieran intentado.
  async function sondearDmca(sin: Src) {
    if (!rdLinked) return;
    const cand = view
      .filter((x) => x !== sin && x.magnet && !x.url && !x.local && !marcaRd(x))
      .filter((x) => {
        const h = hashDe(x);
        return !!h && !okRd(h) && !sondeadas.has(h.toLowerCase());
      })
      .slice(0, MAX_SONDEO);
    if (!cand.length) return;
    try {
      const r = await invoke<boolean[]>("rd_sondear_dmca", { magnets: cand.map((x) => x.magnet) });
      cand.forEach((x, k) => {
        if (r[k]) anotarFallaRd(hashDe(x), capRd, "BLOQUEADO_DMCA: sondeo");
        else sondeadas.add(hashDe(x)!.toLowerCase());
      });
      dbg(`sondeo DMCA: ${r.filter(Boolean).length}/${cand.length} bloqueadas`);
    } catch (e) {
      dbg(`sondeo DMCA falló (no bloquea): ${String(e).slice(0, 60)}`);
    }
  }

  // true = quedó la oferta en pantalla (el que llama no lanza). No se ofrece
  // si el usuario eligió esa fuente a mano, ni al pasar de la TV al equipo.
  // `revisadas`: cuántas se inspeccionaron sin el idioma (verifyEsTracks).
  async function ofrecerOpciones(url: string, s: Src, elegida: boolean, revisadas: number): Promise<boolean> {
    if (elegida || desdeForzado != null || !vivo) return false;
    const mio = intento;
    resolvingMsg = "Revisando las otras versiones…";
    // Sin la verificación activada no se inspeccionó nada: se mira al menos
    // la que va a sonar (el hardsub no expone pistas, ver playFrom).
    const inspeccionar = s._es === undefined && !s.hardsub && !s.local;
    await Promise.all([
      sondearDmca(s),
      inspeccionar ? revisarIdioma(url, s) : null,
    ]);
    if (!vivo) return false;
    // Cancelado mientras se revisaba: true = el que llama no lanza nada.
    if (mio !== intento) return true;
    const n = bloqueadasDmca(s).length;
    const sinIdioma = s._es === "none";
    if (!n && !sinIdioma) return false;
    resolving = false;
    oferta = { url, s, n, sinIdioma, revisadas: Math.max(revisadas, 1) };
    ofertaFoco = 0;
    ofertaSeg = OFERTA_SEG;
    ofertaPausada = false;
    if (ofertaTimer) clearInterval(ofertaTimer);
    ofertaTimer = setInterval(() => {
      ofertaSeg--;
      if (ofertaSeg <= 0) void accionOferta("ver");
    }, 1000);
    dbg(`oferta: ${s.title.slice(0, 40)} sinIdioma=${sinIdioma}, ${n} DMCA para torrent`);
    return true;
  }

  function avisoSinIdioma() {
    void mpv(["show-text", `Sin ${idiomaProbe().texto} en el archivo: usando subtítulos externos`, "4000"]);
  }

  async function accionOferta(id: "ver" | "otras") {
    const o = oferta;
    if (ofertaTimer) clearInterval(ofertaTimer);
    ofertaTimer = null;
    if (!o) return;
    oferta = null;
    if (id === "otras") {
      // A la lista, parado en la primera bloqueada (o en otra que no se sepa
      // sin el idioma): ahí se elige cuál.
      agrupar();
      const otra = bloqueadasDmca(o.s)[0] ?? view.find((x) => x !== o.s && x._es !== "none");
      const i = otra ? view.indexOf(otra) : -1;
      if (i >= 0) focusIdx = i;
      avisoLista = [
        o.sinIdioma ? `La que abrió no trae ${idiomaProbe().texto}.` : "",
        o.n
          ? "Las bloqueadas en Real-Debrid por derechos de autor se ven por torrent: elige una."
          : "Elige otra de la lista.",
      ]
        .filter(Boolean)
        .join(" ");
      scrollFocused();
      return;
    }
    resolving = true;
    resolvingMsg = "Abriendo reproductor…";
    let fallaTv = "";
    try {
      await launch(o.url, o.s);
      if (o.sinIdioma) avisoSinIdioma();
    } catch (e) {
      const m = e instanceof Error ? e.message : String(e);
      if (m.includes("TV_FALLA") || m.includes("TV_INCOMPATIBLE")) {
        fallaTv = m;
      } else if (m.includes("TV_CORTADO")) {
        error = "";
      } else {
        error = m.replace(/^.*TV_RED:\s*/, "");
      }
    } finally {
      resolving = false;
    }
    if (fallaTv) pararPorTv(view.indexOf(o.s), o.s, fallaTv);
  }

  // La TV no pudo con esta versión. NO se salta a otra por su cuenta: una
  // película es una versión, la misma en el equipo y en la TV (mismo archivo,
  // mismo audio). Se vuelve a la lista parado en ella, con el motivo, y el
  // usuario decide: verla aquí (T) u otra versión.
  function pararPorTv(i: number, s: Src, err: string) {
    resolving = false;
    error = "";
    if (i >= 0) focusIdx = i;
    const motivo = err.replace(/^.*TV_(FALLA|INCOMPATIBLE):\s*/, "");
    avisoLista =
      `${castTvNombre} no pudo con esta versión (${motivo}). ` +
      "Presiona T para verla en este equipo, o elige otra versión.";
    dbg(`TV no pudo con ${s.title.slice(0, 40)}: ${motivo}`);
    scrollFocused();
  }

  // Por torrent, pedida a mano: vale aunque la descarga local no esté
  // activada (es lo único que abre la sesión torrent sin esa opción).
  async function verPorTorrent(i: number, s: Src) {
    focusIdx = i;
    avisoLista = "";
    if (!(await playViaTorrent(s)) && !error && !torrentCancel) {
      error = "El torrent no arrancó: casi siempre es falta de gente compartiéndolo. Prueba otra fuente.";
    }
  }

  // ---- RD ya no pudo con la fuente elegida ----------------------------------

  type BotonRd = { id: "torrent" | "reintentar" | "otra"; label: string };
  const botonesRd = $derived<BotonRd[]>(
    avisoRd
      ? [
          ...(avisoRd.s.magnet ? [{ id: "torrent" as const, label: "🧲 Verla por torrent" }] : []),
          { id: "reintentar", label: "🔁 Probar RD otra vez" },
          { id: "otra", label: "↩ Elegir otra" },
        ]
      : [],
  );

  async function accionRd(id: BotonRd["id"]) {
    const a = avisoRd;
    if (!a) return;
    avisoRd = null;
    if (id === "otra") return;
    if (id === "reintentar") {
      olvidarFallaRd(hashDe(a.s), capRd);
      await playFrom(a.i);
      return;
    }
    await verPorTorrent(a.i, a.s);
  }

  // ---- La red no da ---------------------------------------------------------

  // El vigilante concluyó que esto no se puede ver en vivo. Se corta el video
  // (con el archivo cortándose cada diez segundos igual no se veía) y se
  // ofrecen las dos salidas honestas.
  async function redNoDa(m: MotivoRendicion, url: string, s: Src) {
    dbg(`red no da (${m.tipo}): necesita ${m.necesario} B/s, mide ${m.medido} B/s`);
    rendicionSrc = { url, s };
    rendicion = m;
    // El cierre de mpv emite "mpv:state"=false, que por defecto cierra el
    // picker entero. Esta bandera dice que no: la pantalla que sigue es esta.
    cambiandoFuente = true;
    stopMpvPoll();
    try {
      await invoke("mpv_stop");
    } catch {
      /* ya estaba cerrado */
    }
    playing = false;
    desdeTorrent = false;
  }

  /** "Bajarla y verla después": a la cola y a otra cosa. */
  async function rendicionBajar() {
    const pos = rendicion?.pos ?? 0;
    rendicion = null;
    const n = await encolarPendiente([
      {
        clave,
        season,
        episode,
        title,
        etiqueta: season != null && episode != null ? `T${season} E${episode}` : "",
        imdbId,
        kind,
        originalTitle,
        kitsuId,
      },
    ]);
    notify(
      "info",
      n ? "En la cola" : "Ya estaba pedida",
      `${title} — te avisamos cuando esté lista${pos > 60 ? " (retoma donde ibas)" : ""}.`,
    );
    onClose();
  }

  /** "Seguir igual": retoma donde iba, con la espera en el tope y sin más avisos. */
  async function rendicionSeguir() {
    const m = rendicion;
    const r = rendicionSrc;
    rendicion = null;
    if (!r) return;
    sinRendirse = true;
    resolving = true;
    resolvingMsg = "Volviendo al video…";
    try {
      await launch(r.url, r.s, m?.pos ?? 0);
    } catch (e) {
      error = `No se pudo retomar: ${String(e)}`;
      resolving = false;
    }
  }

  // ---- Bajar para después --------------------------------------------------

  // Encola la descarga y vuelve: acá NO se reproduce nada. El aviso de que
  // terminó lo da el poll de la cola (torrents.svelte.ts) y a partir de ahí la
  // ficha muestra "ya está en tu equipo".
  async function encolar(s: Src) {
    if (!sePuedeBajar(s)) {
      error = s.magnet || s.links?.length
        ? "Esa versión se baja con Real-Debrid o con la descarga local, y no tienes ninguna activa."
        : "Esa fuente es streaming directo, no un archivo: no se puede bajar.";
      return;
    }
    encolando = true;
    error = "";
    try {
      // Sin buffer de arranque: nadie está esperando para ver. El cliente baja
      // igual de forma secuencial, así que si después la abres a mitad de
      // descarga el inicio ya va a estar.
      const added = await bajarFuente(s, title, season ?? null, episode ?? null);
      await registrarDescarga({
        clave,
        season,
        episode,
        infoHash: added.info_hash,
        ruta: added.path,
        releaseTitle: s.title || added.name,
        quality: s.quality,
        sizeBytes: added.size_bytes,
      });
      startQueuePoll();
      notify(
        "info",
        "Bajando para después",
        `${title} · ${QLABEL[s.quality] || ""} · ${fmtBytes(added.size_bytes)}`,
      );
      dbg(`encolada ${added.name} (${added.size_bytes} B)`);
      onClose();
    } catch (e) {
      encolando = false;
      dbg(`encolar falló: ${String(e).slice(0, 100)}`);
      error = `No se pudo encolar: ${String(e)}`;
    }
  }

  // ---- Plan B: torrent local ---------------------------------------------

  // Baja el torrent con el cliente local y arranca mpv apenas hay buffer. Lo
  // que RD niega por DMCA se baja igual del swarm; el costo es que tu IP queda
  // visible ahí (por eso config.torrentLocal es opt-in) y que la velocidad
  // depende de los seeds, no de la fibra de RD.
  async function playViaTorrent(s: Src): Promise<boolean> {
    if (!s.magnet) return false;
    resolving = false;
    error = "";
    torrenting = true;
    torrentCancel = false;
    torrentSlow = false;
    torrentStat = null;
    torrentSrc = s;
    torrentId = null;
    torrentReutilizado = false;
    torrentHash = "";
    torrentMsg = "Buscando gente que la comparta…";
    const t0 = Date.now();
    // El torrent ya estaba (otro capítulo del pack): si este falla, se queda.
    let reutilizado = false;
    let hashNuevo = "";
    try {
      const added = await addTorrent(
        s.magnet,
        title,
        config.torrentBufferMb,
        pistaDe(s, season ?? null, episode ?? null),
      );
      reutilizado = added.reutilizado;
      torrentReutilizado = reutilizado;
      hashNuevo = torrentHash = added.info_hash;
      if (torrentCancel) return false;
      torrentId = added.id;
      // Queda anotado a QUÉ título pertenece este archivo. Se registra ya (con
      // completa=0), no al terminar: si la app se cierra a mitad, la fila
      // existe y el poll de la cola la marca completa cuando llegue al final.
      void registrarDescarga({
        clave,
        season,
        episode,
        infoHash: added.info_hash,
        ruta: added.path,
        releaseTitle: s.title || added.name,
        quality: s.quality,
        sizeBytes: added.size_bytes,
      });
      dbg(`torrent local id=${added.id} ${added.name} (${added.size_bytes} B)`);
      archivoTorrent = added.path || added.name || "";
      torrentMsg = "Descargando el inicio…";
      for (;;) {
        if (torrentCancel) return false;
        const st = await torrentStatus(added.id);
        torrentStat = st;
        if (st.state === "error") throw new Error(st.error || "el torrent falló");
        if (st.buffer_ready) break;
        torrentSlow = Date.now() - t0 > SLOW_AFTER_MS;
        await sleep(1000);
      }
      if (torrentCancel) return false;
      torrenting = false;
      desdeTorrent = true;
      // Sigue bajando de fondo mientras se ve: el poll de la cola lo muestra.
      startQueuePoll();
      recordarPack(clave, season ?? null, s, "local", added.pack);
      await launch(added.stream_url, s);
      notify(
        "warn",
        "Viendo desde descarga local",
        rdLinked
          ? "Real-Debrid no tiene esta versión (derechos de autor). La estás bajando y compartiendo tú."
          : "Sin Real-Debrid: la estás bajando y compartiendo tú. Tu IP queda visible para el resto del torrent.",
      );
      void mpv([
        "show-text",
        rdLinked
          ? "Descarga local: Real-Debrid no la tiene"
          : "Descarga local: sin Real-Debrid",
        "5000",
      ]);
      return true;
    } catch (e) {
      torrenting = false;
      dbg(`torrent local falló: ${String(e).slice(0, 100)}`);
      error = `Descarga local: ${String(e)}`;
      // No dejar el torrent muerto ocupando la cola y el disco. Salvo que ya
      // estuviera: lleva los otros capítulos del pack.
      const id = torrentId;
      torrentId = null;
      if (id !== null && !reutilizado) {
        try {
          await removeTorrent(id, true);
        } catch {
          /* ya no estaba */
        }
      }
      // Se borró el archivo: no hay copia local de este título que ofrecer.
      // Solo la fila de ESTE torrent, y solo si se borró: si ya estaba en la
      // sesión sigue bajando y la fila sigue valiendo.
      if (hashNuevo && !reutilizado) {
        void olvidarDescarga(clave, season ?? -1, episode ?? -1, hashNuevo);
      }
      return false;
    }
  }

  // "Que siga bajando de fondo": deja el torrent en la cola y vuelve al menú.
  // Avisamos por notificación cuando termine.
  function torrentToQueue() {
    torrentCancel = true;
    torrenting = false;
    startQueuePoll();
    notify(
      "info",
      "Descargando en segundo plano",
      torrentSrc?.title || title,
    );
    onClose();
  }

  // Cancelar de verdad: saca el torrent y borra lo bajado a medias.
  async function torrentAbort() {
    torrentCancel = true;
    torrenting = false;
    const id = torrentId;
    torrentId = null;
    // Ya bajaba de antes (la descarga de este título, u otro capítulo del
    // pack): cancelar la espera no es tirar lo bajado. Queda en la cola.
    if (id !== null && torrentReutilizado) {
      startQueuePoll();
      return;
    }
    if (id !== null) {
      const hash = torrentHash || undefined;
      try {
        await removeTorrent(id, true);
      } catch {
        /* si ya no existe, da igual */
      }
      void olvidarDescarga(clave, season ?? -1, episode ?? -1, hash);
    }
  }

  function startMpvPoll() {
    stopMpvPoll();
    mpvPoll = setInterval(async () => {
      try {
        const alive = await invoke<boolean>("mpv_running");
        if (!alive) {
          stopMpvPoll();
          if (!cambiandoFuente) onClose();
        }
      } catch {
        /* sigue intentando */
      }
    }, 1500);
  }
  function stopMpvPoll() {
    if (mpvPoll !== null) {
      clearInterval(mpvPoll);
      mpvPoll = null;
    }
  }

  const sleep = (ms: number) => new Promise((r) => setTimeout(r, ms));
  // Manda un comando JSON-IPC a mpv (set propiedad, sub-add, etc.).
  const mpv = (args: unknown[]) => invoke("mpv_cmd", { args }).catch(() => {});


  // NIVELES 2-3: la verdad del contenedor. Lee las pistas reales de mpv y elige
  // según la preferencia. Solo baja subs externos si el archivo no trae una
  // pista COMPLETA en el idioma de Configuración.
  async function applyPreferredTracks() {
    // mpv tarda un momento en demuxear y exponer las pistas tras abrir.
    let tracks: MpvTrack[] = [];
    for (let i = 0; i < 15; i++) {
      tracks = await invoke<MpvTrack[]>("mpv_tracks").catch(() => []);
      if (tracks.some((t) => t.kind === "audio")) break;
      await sleep(400);
    }
    const audios = tracks.filter((t) => t.kind === "audio");
    const subs = tracks.filter((t) => t.kind === "sub");
    const iAudio = mejorAudio(audios, idiomaContenido(), varianteEs());
    const esAudio = iAudio >= 0 ? audios[iAudio] : undefined;
    const lang = config.subsLang || "es";

    if (config.subMode === "dub" && esAudio) {
      // Audio en el idioma de la app embebido: selecciónalo y oculta subtítulos.
      await mpv(["set", "aid", String(esAudio.id)]);
      await mpv(["set", "sub-visibility", "no"]);
      dbg(`audio ${idiomaContenido()} embebido id=${esAudio.id}`);
      return;
    }
    // "Sin subtítulos": ni externos ni los que traiga el archivo (mpv puede
    // activar uno solo, por la marca "default" del contenedor).
    if (lang === "off") {
      await mpv(["set", "sid", "no"]);
      dbg("subtítulos apagados en Configuración");
      return;
    }
    // Subtitulado (o doblado sin audio ES): audio original + subs del idioma.
    const { completa, forzada } = elegirPistaSub(subs, lang);
    if (completa) {
      await mpv(["set", "sid", String(completa.id)]);
      await mpv(["set", "sub-visibility", "yes"]);
      dbg(`sub ${lang} embebido id=${completa.id}`);
      return;
    }
    // No trae una completa en el idioma → externo (Wyzie o OpenSubtitles).
    // Una forzada solo traduce carteles: no alcanza para ver la película,
    // pero es mejor que nada si no aparece un externo.
    if (await loadExternalSub()) return;
    if (forzada) {
      await mpv(["set", "sid", String(forzada.id)]);
      await mpv(["set", "sub-visibility", "yes"]);
      dbg(`solo forzado ${lang} embebido id=${forzada.id}`);
    }
  }

  // Series: sin capítulo, las APIs devuelven subtítulos de cualquier episodio.
  function capituloSubs() {
    return season != null && episode != null ? { season, episode } : {};
  }

  // URL de un subtítulo externo. "" = no hay. Lista Wyzie + OpenSubtitles
  // (listar no gasta cuota), ordenada para que primero vaya el que calza con
  // esta fuente, y solo resuelve el enlace del elegido.
  async function buscarSubUrl(): Promise<{ url: string; key: string }> {
    const nada = { url: "", key: "" };
    const lang = config.subsLang || "es";
    if (lang === "off") return nada;
    const { release, videoUrl } = player.nowPlaying;
    const elegido = mejorSubtitulo(
      await buscarSubtitulos(imdbId, capituloSubs(), { release, videoUrl }),
    );
    if (!elegido) return nada;
    try {
      const url = await enlaceSub(elegido);
      dbg(`sub externo: ${elegido.label.slice(0, 70)}`);
      return { url, key: claveSub(elegido) };
    } catch (e) {
      dbg(`sub externo fail: ${String(e).slice(0, 80)}`);
      return nada;
    }
  }

  // Subtítulos externos en mpv. Carga la URL directo con sub-add (no hace
  // falta bajar a disco).
  async function loadExternalSub(): Promise<boolean> {
    const lang = config.subsLang || "es";
    const { url, key } = await buscarSubUrl();
    if (!url) {
      dbg(`sin subtítulos ${lang} (embebidos ni externos)`);
      return false;
    }
    // Guardar el .srt en Descargas (para coleccionarlos) y cargar el archivo
    // local en mpv. Si falla la descarga a disco, se carga la URL directa.
    let toLoad = url;
    try {
      const fname = `${title} [${lang}]`;
      const path = await invoke<string>("subtitle_save", { url, filename: fname });
      if (path) {
        toLoad = path;
        dbg(`sub guardado: ${path}`);
      }
    } catch (e) {
      dbg(`no se pudo guardar sub, uso URL: ${String(e).slice(0, 60)}`);
    }
    // Antes del sub-add: así la pista ya tiene identidad cuando el
    // reproductor la ve aparecer y busca su sincronía recordada.
    if (key) await invoke("mpv_sub_key", { path: toLoad, key }).catch(() => {});
    await mpv(["sub-add", toLoad, "select"]);
    await mpv(["set", "sub-visibility", "yes"]);
    return true;
  }

  // Botones "Capítulo anterior / siguiente" del bar. Se avisan después de cada
  // mpv_play (que los apaga) y otra vez si la página termina de calcularlos
  // con el video ya en pantalla.
  function avisarVecinos() {
    const v = kind === "movie" ? { anterior: false, siguiente: false } : vecinos;
    void invoke("mpv_vecinos", { anterior: v.anterior, siguiente: v.siguiente }).catch(() => {});
  }
  $effect(() => {
    void vecinos.anterior;
    void vecinos.siguiente;
    if (enMpv) avisarVecinos();
  });

  async function stopMpv() {
    stopMpvPoll();
    detenerVigilancia();
    try {
      await invoke("mpv_stop");
    } catch {
      /* ignore */
    }
    onClose();
  }

  $effect(() => () => {
    stopMpvPoll();
    detenerVigilancia();
  });

  // Con libmpv embebido el video se cierra desde DENTRO (Esc en el reproductor
  // → backend hace stop() y emite "mpv:state"=false). El webview estuvo oculto
  // y su timer de poll pudo quedar suspendido, así que NO dependemos del poll:
  // escuchamos el evento y volvemos al menú al recibir false.
  $effect(() => {
    let un: UnlistenFn | undefined;
    void listen<boolean>("mpv:state", (e) => {
      if (e.payload === false) {
        stopMpvPoll();
        if (soltandoVideo) {
          soltandoVideo = false;
          return;
        }
        // Suspendido para "Pasar a la TV": la pantalla de la TV sigue aquí.
        if (aTv) return;
        if (terminoSolo) {
          terminoSolo = false;
          return; // la página ya decidió: menú o siguiente capítulo
        }
        if (cambiandoFuente) {
          cambiandoFuente = false;
          volverALista();
          return;
        }
        onClose();
      }
    }).then((u) => (un = u));
    return () => {
      if (un) un();
    };
  });

  // Fin de reproducción: el backend avisa antes de cerrar. Dos casos distintos:
  //   - terminó de verdad → decide la página (menú o siguiente capítulo);
  //   - se cortó a mitad (stream muerto) → esta fuente no sirve, se vuelve a la
  //     lista con ella marcada para elegir otra.
  $effect(() => {
    let un: UnlistenFn | undefined;
    void listen<FinPayload>("mpv:fin", (e) => {
      terminoSolo = true;
      stopMpvPoll();
      if (!esFinReal(e.payload)) {
        dbg("corte a mitad: vuelvo a la lista de fuentes");
        const pos = Math.floor(e.payload?.pos ?? 0);
        const actual = playingSrc;
        volverALista();
        // Queda elegida la siguiente que no se probó ni bloqueó RD, y elegir
        // cualquiera retoma en el mismo minuto. No arranca sola: un Enter.
        const desde = actual ? view.indexOf(actual) : focusIdx;
        const sig = view.findIndex((x, k) => k > desde && !esProbada(x) && !marcaRd(x));
        if (sig >= 0) focusIdx = sig;
        if (pos > 30) desdeForzado = pos;
        error = "";
        const min = minutoTxt(pos);
        avisoLista =
          `Esa versión se cortó en ${min}. ` +
          (sig >= 0
            ? `Quedó elegida la siguiente: Enter para seguir desde ${min}.`
            : `Elige otra de la lista para seguir desde ${min}.`);
        scrollFocused();
      }
    }).then((u) => (un = u));
    return () => {
      if (un) un();
    };
  });

  // "Cambiar fuente" desde el reproductor: vuelve a la lista con la fuente que
  // estaba sonando marcada, para no volver a elegir la misma sin querer.
  $effect(() => {
    let un: UnlistenFn | undefined;
    void listen("player:cambiar-fuente", () => {
      cambiandoFuente = true;
      stopMpvPoll();
      volverALista();
    }).then((u) => (un = u));
    return () => {
      if (un) un();
    };
  });

  function volverALista() {
    detenerVigilancia();
    // Otra fuente es otra red y otro peso: la decisión anterior no la ata.
    sinRendirse = false;
    if (playing && playingSrc) descartar(playingSrc);
    playing = false;
    playingTitle = "";
    playingSrc = null;
    desdeTorrent = false;
    desdeLocal = false;
    resolving = false;
    resolvingMsg = "";
    setTimeout(() => scrollFocused(), 50);
  }

  function move(d: number) {
    if (!total) return;
    let i = focusIdx + d;
    if (i < 0) i = 0;
    if (i > total - 1) i = total - 1;
    focusIdx = i;
    scrollFocused();
  }

  function activate() {
    dbg(`activate focusIdx=${focusIdx} back=${backIdx} web=${webIdx}`);
    if (focusIdx === backIdx) return onClose();
    if (focusIdx === webIdx) return onWeb();
    if (focusIdx === rebuscarIdx) return rebuscar();
    if (!view[focusIdx]) return;
    if (descargarSolo) return void encolar(view[focusIdx]);
    void playFrom(focusIdx, true);
  }

  // Buscar de nuevo sin salir del selector (los errores mandaban a un
  // "Rebuscar fuentes" que estaba en otra pantalla). La precarga ya se usó,
  // así que load() pregunta a los scrapers otra vez. La lista nueva se elige
  // a mano: nada arranca solo.
  function rebuscar() {
    intento++;
    cancelado = true;
    orden = "rec";
    error = "";
    avisoLista = "";
    sources = [];
    focusIdx = 0;
    void load();
  }

  /** 2412 → "40:12"; con horas, "1:05:03". */
  function minutoTxt(seg: number): string {
    const h = Math.floor(seg / 3600);
    const m = Math.floor((seg % 3600) / 60);
    const s = String(seg % 60).padStart(2, "0");
    return h ? `${h}:${String(m).padStart(2, "0")}:${s}` : `${m}:${s}`;
  }

  // ---- Fila de fuente en dos niveles ----------------------------------------
  // Antes cada fila mostraba el nombre crudo del release, hasta 5 chips
  // técnicos y 9 avisos, todo en 10-12 px: ilegible desde el sofá.
  const TECNICOS = new Set(["HEVC", "AV1", "H264", "DV", "HDR10+", "HDR", "Atmos", "TrueHD", "DTS", "DD+", "AC3"]);
  function tecnicaFila(s: Src): string[] {
    return infoChips(s).filter((c) => TECNICOS.has(c));
  }
  /**
   * Idioma en tres estados que no se confunden: comprobado en el archivo (✓/✗),
   * deducido del nombre (≈, con la nota) o desconocido (?). Antes lo
   * desconocido era una línea vacía, que parecía "no tiene".
   */
  function idiomaFila(s: Src): { txt: string; nota?: string; cls: "ok" | "no" | "nombre" | "nada" } {
    const idi = idiomaProbe().texto;
    if (s._es === "audio") return { txt: `✓ Audio en ${idi}`, cls: "ok" };
    if (s._es === "subs") return { txt: `✓ Subtítulos en ${idi}`, cls: "ok" };
    if (s._es === "none") return { txt: `✗ Sin ${idi}`, cls: "no" };
    if (s.hardsub) {
      const cual = s.hardsub === "lat" ? "latinos" : s.hardsub === "cast" ? "en castellano" : "en inglés";
      return { txt: `≈ Subtítulos ${cual}`, nota: "quemados en la imagen", cls: "nombre" };
    }
    const chips = infoChips(s)
      .filter((c) => !TECNICOS.has(c))
      .map((c) => (c === "ES" ? "Español" : c === "MULTi" ? "Multi" : c));
    if (/vose|v\.o\.s\.e|subtitulad/.test((s.title || "").toLowerCase())) chips.push("Subtitulada");
    if (chips.length) return { txt: `≈ ${chips.join(" · ")}`, nota: "según el nombre", cls: "nombre" };
    return { txt: "? Idioma sin confirmar", cls: "nada" };
  }
  /** Cómo abre, siempre dicho: un hueco no explicaba nada. */
  function estadoFila(s: Src): string {
    if (s.local) return "📁 En tu equipo";
    if (s.links?.length) return "☁️ Vía Real-Debrid";
    if (s.hardsub) return `${HARDSUB_LABEL[s.hardsub] || "🔗 Enlace directo"} · abre ya`;
    if (marcaRd(s)) return s.magnet ? "🧲 Se ve por torrent" : "";
    if (s.rd_cached) return "⚡ Abre ya";
    if (rdLinked && s.magnet) return "⏳ Real-Debrid la baja primero";
    if (s.magnet && config.torrentLocal) return "🧲 Se baja mientras la ves";
    if (s.url) return "🔗 Enlace directo";
    return "";
  }
  /** Gente compartiendo: solo importa si la fuente depende del torrent. */
  function semillasCuentan(s: Src): boolean {
    return !!s.seeders && !!s.magnet && !s.local && !s.rd_cached && !s.hardsub && !s.links?.length;
  }
  /** Avisos, por prioridad y como mucho tres. */
  function avisosFila(s: Src): { txt: string; cls: string; title?: string }[] {
    const out: { txt: string; cls: string; title?: string }[] = [];
    const f = marcaRd(s);
    if (f) out.push({ txt: `⛔ Real-Debrid: ${f.corto}`, cls: "sp-es-no", title: f.motivo });
    if (destinoTv && s._tv) out.push({ txt: `📺✗ ${s._tv}`, cls: "sp-es-no", title: s._tv });
    if (esProbada(s)) out.push({ txt: "↩ Ya probada", cls: "sp-probada" });
    if (prefScore(s, kind)) out.push({ txt: "★ Preferida", cls: "sp-pref" });
    if (s._variante) out.push({ txt: "↳ Parecida", cls: "sp-probada" });
    return out.slice(0, 3);
  }

  function scrollFocused() {
    queueMicrotask(() => {
      document
        .querySelector<HTMLElement>(".sp-row.focused, .sp-foot-btn.focused")
        ?.scrollIntoView({ block: "nearest" });
    });
  }

  function onKey(e: KeyboardEvent) {
    if (casting) {
      const n = castBtns.length;
      if (e.key === "ArrowRight" || e.key === "ArrowDown") {
        e.preventDefault();
        castFoco = (castFoco + 1) % n;
        scrollFocused();
      } else if (e.key === "ArrowLeft" || e.key === "ArrowUp") {
        e.preventDefault();
        castFoco = (castFoco - 1 + n) % n;
        scrollFocused();
      } else if (e.key === "Enter") {
        e.preventDefault();
        void castAccion(castBtns[castFoco].id);
      } else if (e.key === " ") {
        e.preventDefault();
        if (tvTermino == null) void castAccion("pausa");
      } else if (e.key === "Escape" || e.key === "Backspace") {
        e.preventDefault();
        if (subsTv != null) {
          subsTv = null;
          castFoco = 0;
        } else if (menuTv != null) {
          menuTv = null;
          castFoco = 0;
        } else void castAccion("navegar");
      }
      return;
    }
    if (aTv) {
      e.preventDefault();
      if (aTvBuscando) {
        if (e.key === "Escape" || e.key === "Backspace") castCancel = true;
      } else if (["ArrowRight", "ArrowLeft", "ArrowDown", "ArrowUp"].includes(e.key)) {
        aTvFoco = 1 - aTvFoco;
      } else if (e.key === "Enter") {
        void aTvAccion(aTvFoco === 0 ? "transmitir" : "aqui");
      } else if (e.key === "Escape" || e.key === "Backspace") {
        void aTvAccion("aqui");
      }
      return;
    }
    if (playing) {
      if (e.key === "Escape" || e.key === "Backspace") {
        e.preventDefault();
        void stopMpv();
      } else if (e.key === "Enter") {
        e.preventDefault();
        // Doble Enter del control (o la tecla mantenida) cortaba el video
        // apenas abría. Enter detiene solo si es deliberado: sin repetición
        // y pasado el arranque.
        if (!e.repeat && Date.now() - playingDesde > GRACIA_ENTER_MS) void stopMpv();
      }
      return;
    }
    if (torrenting) {
      if (e.key === "Escape" || e.key === "Backspace") {
        e.preventDefault();
        void torrentAbort();
      } else if (e.key === "Enter" && torrentSlow) {
        e.preventDefault();
        torrentToQueue();
      }
      return;
    }
    // Encolando: addTorrent está esperando la metadata del magnet y no se puede
    // cortar a mitad. Se ignora el teclado hasta que responda.
    if (encolando) return;
    if (avisoRd) {
      e.preventDefault();
      const n = botonesRd.length;
      if (e.key === "ArrowRight" || e.key === "ArrowDown") avisoRdFoco = (avisoRdFoco + 1) % n;
      else if (e.key === "ArrowLeft" || e.key === "ArrowUp") avisoRdFoco = (avisoRdFoco - 1 + n) % n;
      else if (e.key === "Enter" || e.key === " ") void accionRd(botonesRd[avisoRdFoco].id);
      else if (e.key === "Escape" || e.key === "Backspace") void accionRd("otra");
      return;
    }
    // T = a la TV también mientras se buscan fuentes o se ofrecen otras: con
    // Descubrir automático es justo cuando se aprieta, y el destino se mira
    // recién al lanzar.
    const teclaTv = (e.key === "t" || e.key === "T") && !descargarSolo;
    if (oferta) {
      e.preventDefault();
      if (teclaTv) toggleDestino();
      else if (["ArrowRight", "ArrowDown", "ArrowLeft", "ArrowUp"].includes(e.key)) {
        pausarOferta();
        ofertaFoco = 1 - ofertaFoco;
      }
      else if (e.key === "Enter" || e.key === " ") void accionOferta(ofertaFoco === 0 ? "ver" : "otras");
      else if (e.key === "Escape" || e.key === "Backspace") void accionOferta("otras");
      return;
    }
    if (rendicion) {
      if (e.key === "Enter" || e.key === " ") {
        e.preventDefault();
        void rendicionBajar();
      } else if (e.key === "Escape" || e.key === "Backspace") {
        e.preventDefault();
        rendicion = null;
        volverALista();
      }
      return;
    }
    if (resolving) {
      if (teclaTv) {
        e.preventDefault();
        toggleDestino();
      } else if (e.key === "Escape" || e.key === "Backspace") {
        e.preventDefault();
        // El resolve sigue en backend, pero el intento queda invalidado: lo
        // que vuelva ya no abre el reproductor (ver `intento`).
        cancelarIntento();
        resolving = false;
        castCancel = true; // si la TV estaba cargando, se corta
      }
      return;
    }
    if (teclaTv) {
      e.preventDefault();
      toggleDestino();
      return;
    }
    switch (e.key) {
      case "ArrowDown":
        e.preventDefault();
        move(1);
        break;
      case "ArrowUp":
        e.preventDefault();
        move(-1);
        break;
      case "ArrowLeft":
        e.preventDefault();
        cycleFam(-1);
        break;
      case "ArrowRight":
        e.preventDefault();
        cycleFam(1);
        break;
      case "Enter":
      case " ":
        e.preventDefault();
        activate();
        break;
      case "Escape":
      case "Backspace":
        e.preventDefault();
        onClose();
        break;
    }
    // Letras de la lista. Con Ctrl/Alt son de otro (Ctrl+R recarga, etc.).
    if (e.ctrlKey || e.metaKey || e.altKey) return;
    switch (e.key.toLowerCase()) {
      case "r":
        e.preventDefault();
        rebuscar();
        break;
      case "o":
        e.preventDefault();
        cicloOrden();
        break;
      case "l":
        e.preventDefault();
        cicloIdioma();
        break;
      case "i":
        e.preventDefault();
        verInfo = !verInfo;
        scrollFocused();
        break;
      case "v":
        e.preventDefault();
        desapilar(view[focusIdx]);
        break;
    }
  }

  load();
</script>

<svelte:window onkeydown={onKey} />

<div class="sp-root">
  <FondoDifuminado src={backdrop} blur={10} escala={1.06}
    velo="linear-gradient(90deg, rgba(8, 8, 12, 0.95) 0%, rgba(8, 8, 12, 0.72) 55%, rgba(8, 8, 12, 0.88) 100%), linear-gradient(0deg, rgba(8, 8, 12, 0.9) 0%, rgba(8, 8, 12, 0.25) 60%)" />
  <div class="sp-hint-back">Esc o Backspace para volver</div>

  <div class="sp-content">
    <header class="sp-head">
      <h2 class="sp-title-h">{title}</h2>
      <span class="sp-sub">
        {#if descargarSolo}Elige qué versión bajar
        {:else if famFilter === "hardsub"}Enlace directo
        {:else if famFilter === "torrent"}{rdLinked ? "Torrents vía Real-Debrid" : "Torrents"}
        {:else}Elige una fuente{/if}
        {#if resumen && !loading}<span class="sp-resumen"> · {resumen}</span>{/if}
      </span>
      {#if cast.tv && !descargarSolo}
        <button
          class="sp-dest"
          class:tv={destinoTv}
          onclick={toggleDestino}
          title="Cambiar dónde se ve (tecla T)"
        >
          {destinoTv ? `📺 En ${cast.tv.nombre}` : "💻 En este equipo"}
          <kbd>T</kbd>
        </button>
      {/if}
    </header>

    {#if casting}
      {@const st = cast.estado}
      {@const pct = st && st.duracion > 0 ? Math.min(100, (st.pos * 100) / st.duracion) : 0}
      <div class="sp-center">
        {#if tvTermino != null}
          <p class="sp-playing">📺 La transmisión en {castTvNombre} terminó</p>
          <p class="sp-playing-title">{playingTitle}</p>
          <p class="sp-tor-line">Iba en {fmtTiempo(tvTermino)}</p>
        {:else}
        <p class="sp-playing">📺 En {castTvNombre}</p>
        <p class="sp-playing-title">{playingTitle}</p>
        <button
          class="sp-bar sp-cast-bar"
          aria-label="Saltar a otro minuto"
          title="Clic para saltar a ese minuto"
          onclick={saltarConBarra}
        ><div class="sp-bar-fill" style="width: {pct}%"></div></button>
        <p class="sp-tor-line">
          {#if !st || st.estado === "LOADING" || st.estado === "BUFFERING"}Cargando…
          {:else if st.estado === "PAUSED"}En pausa · {fmtTiempo(st.pos)} de {fmtTiempo(st.duracion)}
          {:else if st.estado === "SIN_CONEXION"}La TV no responde…
          {:else}{fmtTiempo(st.pos)} de {fmtTiempo(st.duracion)}{/if}
        </p>
        {#if audiosTv.length > 1 && audiosTv[castAudio - 1]}
          <p class="sp-tor-line">🎧 Audio: {etiquetaAudio(audiosTv[castAudio - 1], castAudio - 1)}</p>
        {/if}
        {#if subsTvActual}
          <p class="sp-tor-line">💬 Subtítulos: {subsTvActual}</p>
        {/if}
        {#if st && st.estado !== "LOADING"}
          <p class="sp-tor-meta">
            {st.silencio ? "🔇 En silencio" : `🔊 Volumen ${Math.round(st.volumen * 100)}%`}
          </p>
        {/if}
        {#if st?.aviso === "SUBS_SIN_ACCESO"}
          <p class="sp-tor-slow">
            Los subtítulos no llegan a la TV: revisa el firewall en Configuración → Transmitir a la TV.
          </p>
        {/if}
        {/if}
        {#if subsTv != null}
          <p class="sp-tor-line">Elige subtítulos · la TV retoma en el mismo minuto</p>
        {:else if menuTv === "audio"}
          <p class="sp-tor-line">Elige el audio · la TV retoma en el mismo minuto</p>
        {:else if menuTv === "sync"}
          <p class="sp-tor-line">
            Subtítulos {corrimientoTxt(syncPendiente ?? castDesfase)}{syncPendiente != null
              ? " · se aplica al dejar de tocar"
              : ""}
          </p>
        {/if}
        <div class="sp-cast-btns" class:sp-cast-subs={subsTv != null}>
          {#each castBtns as b, i (b.id)}
            <button
              class="sp-foot-btn"
              class:focused={castFoco === i}
              onclick={() => void castAccion(b.id)}
              onmouseenter={() => (castFoco = i)}
            >{b.label}</button>
          {/each}
        </div>
        {#if tvTermino == null}
          <span class="sp-hint">
            Espacio pausa · Esc sigue navegando (la película sigue en la TV)
          </span>
        {/if}
      </div>
    {:else if aTv}
      <div class="sp-center">
        <p class="sp-playing">📺 Pasar a {cast.tv?.nombre ?? "la TV"}</p>
        <p class="sp-playing-title">{playingTitle}</p>
        {#if aTvBuscando}
          <p class="sp-tor-line">{resolvingMsg}</p>
          <span class="sp-hint">Esc cancela y sigues viendo aquí</span>
        {:else}
          <p class="sp-tor-line">
            Sigue en {fmtTiempo(aTv.info.pos)} con el audio y los subtítulos que tienes puestos.
          </p>
          <ul class="sp-tv-avisos">
            {#each aTv.avisos as a (a)}<li>{a}</li>{/each}
          </ul>
          <div class="sp-cast-btns">
            <button
              class="sp-foot-btn"
              class:focused={aTvFoco === 0}
              onclick={() => void aTvAccion("transmitir")}
              onmouseenter={() => (aTvFoco = 0)}
            >📺 Transmitir</button>
            <button
              class="sp-foot-btn"
              class:focused={aTvFoco === 1}
              onclick={() => void aTvAccion("aqui")}
              onmouseenter={() => (aTvFoco = 1)}
            >💻 Seguir aquí</button>
          </div>
        {/if}
      </div>
    {:else if playing}
      <div class="sp-center">
        <p class="sp-playing">▶ Viendo ahora</p>
        <p class="sp-playing-title">{playingTitle}</p>
        {#if desdeLocal}
          <p class="sp-desde-disco">
            📁 Desde tu equipo — ya la tenías bajada. No se usó internet.
          </p>
        {:else if desdeTorrent}
          <p class="sp-desde-local">
            📥 Desde descarga local — Real-Debrid no tenía esta versión.
            Sigue bajando mientras la ves.
          </p>
        {/if}
        <button class="sp-foot-btn focused" onclick={stopMpv}>⏹ Detener y volver</button>
        <span class="sp-hint">Se cierra solo al terminar el video</span>
      </div>
    {:else if loading}
      <div class="sp-center">
        <Spinner tam={34} />
        <p>{cargaMsg}</p>
        {#if cargaSeg >= 12}
          <p class="sp-detalle">Algunos buscadores tardan más de la cuenta ({cargaSeg} s). Sigue buscando…</p>
        {/if}
        <span class="sp-hint">Esc para volver</span>
      </div>
    {:else if avisoRd}
      {@const a = avisoRd}
      <div class="sp-center">
        <p class="sp-tor-head">⛔ Real-Debrid no pudo con esta fuente</p>
        <p class="sp-playing-title">{a.s.title}</p>
        <p class="sp-tor-why">
          Ya se intentó: {a.falla.motivo}. Por eso quedó marcada y no se vuelve
          a probar sola.
          {#if a.s.magnet}
            Por torrent se baja directo de la gente que la comparte, sin pasar
            por Real-Debrid (se baja y se comparte desde tu equipo).
          {/if}
        </p>
        <div class="sp-cast-btns">
          {#each botonesRd as b, k (b.id)}
            <button
              class="sp-foot-btn"
              class:focused={avisoRdFoco === k}
              onclick={() => void accionRd(b.id)}
              onmouseenter={() => (avisoRdFoco = k)}
            >{b.label}</button>
          {/each}
        </div>
      </div>
    {:else if oferta}
      {@const o = oferta}
      {@const idioma = idiomaProbe().texto}
      <div class="sp-center">
        <p class="sp-tor-head">{o.sinIdioma ? `🔎 Sin ${idioma} en esta versión` : "⚡ Lista en Real-Debrid"}</p>
        <p class="sp-playing-title">{o.s.title}</p>
        <!-- Qué pasa (arriba) y qué se puede hacer (abajo), por separado. -->
        {#if o.sinIdioma}
          <p class="sp-tor-why">
            {o.revisadas > 1 ? `Ninguna de las ${o.revisadas} versiones revisadas trae` : "Esta versión no trae"}
            audio ni subtítulos en {idioma}.
          </p>
          <p class="sp-tor-que">Si la ves, se buscan subtítulos en {idioma} aparte.</p>
        {/if}
        {#if o.n}
          <p class="sp-tor-why">
            {o.n === 1 ? "Otra versión no abre" : `Otras ${o.n} versiones no abren`} en Real-Debrid
            (bloqueo por derechos de autor).
          </p>
          <p class="sp-tor-que">Se pueden ver por torrent, por si alguna trae mejor audio o subtítulos.</p>
        {/if}
        <div class="sp-cast-btns">
          <button
            class="sp-foot-btn sp-oferta-ver"
            class:focused={ofertaFoco === 0}
            onclick={() => void accionOferta("ver")}
            onmouseenter={() => (ofertaFoco = 0)}
          >
            {#if !ofertaPausada}
              <span class="sp-oferta-cuenta" style:width="{(ofertaSeg / OFERTA_SEG) * 100}%"></span>
            {/if}
            <span class="sp-oferta-txt">▶ Ver esta{ofertaPausada ? "" : ` (${ofertaSeg})`}</span>
          </button>
          <button
            class="sp-foot-btn"
            class:focused={ofertaFoco === 1}
            onclick={() => void accionOferta("otras")}
            onmouseenter={() => {
              ofertaFoco = 1;
              pausarOferta();
            }}
          >{o.n ? "🧲 Ver las bloqueadas" : "📋 Ver las otras opciones"}</button>
        </div>
        <span class="sp-hint">
          {ofertaPausada
            ? "Enter para elegir · Esc para ver la lista"
            : `Arranca sola en ${ofertaSeg} s · las flechas detienen la cuenta · Esc para ver la lista`}
        </span>
      </div>
    {:else if rendicion}
      {@const m = rendicion}
      <div class="sp-center">
        <p class="sp-tor-head">🐢 La red no da para verla en vivo</p>
        <p class="sp-tor-why">
          {#if m.tipo === "caudal"}
            Este archivo pide {fmtBps(m.necesario)} y la conexión está dando
            {fmtBps(m.medido)}. Con esa diferencia ningún buffer alcanza: se
            cortaría igual, solo que más espaciado.
          {:else}
            Ya subimos el buffer al máximo ({config.cacheWaitMax} s) y sigue
            cortándose.
          {/if}
          {#if desdeTorrent}
            Puede ser que este torrent tenga poca gente compartiéndolo.
          {/if}
        </p>
        <button class="sp-foot-btn focused" onclick={() => void rendicionBajar()}>
          📥 Bajarla y verla después
        </button>
        <button class="sp-foot-btn" onclick={() => void rendicionSeguir()}>
          ▶ Seguir igual, con cortes
        </button>
        <button class="sp-foot-btn" onclick={volverALista}>
          🔄 Probar otra fuente
        </button>
        <span class="sp-hint">
          Bajarla la deja lista para verse sin internet, retomando donde ibas.
        </span>
      </div>
    {:else if encolando}
      <div class="sp-center">
        <Spinner tam={34} />
        <p class="sp-tor-head">📥 Preparando la descarga</p>
        <p class="sp-tor-why">
          Buscando peers del torrent. Cuando termine te avisamos y queda lista
          para verla sin internet.
        </p>
      </div>
    {:else if torrenting}
      <div class="sp-center">
        <Spinner tam={34} />
        <p class="sp-tor-head">📥 Bajándola a tu equipo</p>
        <p class="sp-tor-why">
          {rdLinked
            ? "Real-Debrid no tiene esta versión, pero hay gente compartiéndola:"
            : "Se baja directo de la gente que la comparte:"}
          empieza apenas baje un trozo y sigue bajando mientras la ves.
        </p>
        {#if torrentStat}
          {@const t = torrentStat}
          {@const bufPct = t.buffer_target
            ? Math.min(100, (t.buffered_bytes * 100) / t.buffer_target)
            : 0}
          <div class="sp-bar"><div class="sp-bar-fill" style="width: {bufPct}%"></div></div>
          <p class="sp-tor-line">
            Preparando {Math.round(bufPct)}% · {fmtBytes(t.buffered_bytes)} de
            {fmtBytes(t.buffer_target)}
          </p>
          <p class="sp-tor-meta">
            {fmtSpeed(t.download_bps)} · {t.peers} {t.peers === 1 ? "persona compartiendo" : "personas compartiendo"} · empieza en {fmtEta(t.eta_secs)}
          </p>
        {:else}
          <p class="sp-tor-line">{torrentMsg}</p>
        {/if}
        {#if torrentSlow}
          <p class="sp-tor-slow">Va lenta: poca gente la está compartiendo.</p>
          <button class="sp-foot-btn focused" onclick={torrentToQueue}>
            📥 Seguir bajando de fondo y avisarme
          </button>
        {/if}
        <span class="sp-hint">Esc para cancelar y borrar lo bajado</span>
      </div>
    {:else if resolving}
      <div class="sp-center">
        <Spinner tam={34} />
        <p>{resolvingMsg}</p>
        {#if resolvingDetalle}<p class="sp-detalle">{resolvingDetalle}</p>{/if}
        <span class="sp-hint">Esc para cancelar</span>
      </div>
    {:else}
      {#if error}
        <p class="sp-error">{error}</p>
      {:else if avisoLista}
        <p class="sp-baja-hint">{avisoLista}</p>
      {/if}

      {#if sources.length > 1}
        <div class="sp-tabs">
          {#if showTabs}
            {#each TABS as t}
              <button
                class="sp-tab"
                class:on={famFilter === t.id}
                onclick={() => setFam(t.id)}
              >{t.label} <span class="sp-tab-n">{tabCount(t.id)}</span></button>
            {/each}
            <span class="sp-tab-sep"></span>
          {/if}
          <button class="sp-tab" class:on={filtroIdioma !== "todos"} onclick={cicloIdioma} title="Filtrar por idioma (tecla L)">
            🗣 {etiquetaFiltro(filtroIdioma)} <kbd>L</kbd>
          </button>
          <button class="sp-tab" class:on={orden !== "rec"} onclick={cicloOrden} title="Cambiar el orden (tecla O)">
            ↕ {ORDENES.find((o) => o.id === orden)?.label} <kbd>O</kbd>
          </button>
        </div>
      {/if}

      {#if descargarSolo}
        <p class="sp-baja-hint">
          📥 Se baja de fondo: puedes seguir usando la app. Tope actual:
          {QLABEL[config.torrentMaxQuality]} y {config.torrentMaxGb} GB.
        </p>
      {/if}

      <div class="sp-list">
        {#if !view.length && sources.length}
          <p class="sp-baja-hint">
            Ninguna fuente con estos filtros. <b>L</b> cambia el idioma{showTabs ? " y ←→ el tipo" : ""}.
          </p>
        {/if}
        {#each view as s, i (s.info_hash || s.url || i)}
          {@const avisos = avisosFila(s)}
          {@const estado = estadoFila(s)}
          {@const idi = idiomaFila(s)}
          {#if s._sec && s._sec !== view[i - 1]?._sec}
            <p class="sp-grupo" class:rec={s._sec === "rec"}>{tituloSeccion(s)}</p>
          {/if}
          <button
            data-nav
            class="sp-row"
            class:focused={focusIdx === i}
            class:probada={esProbada(s)}
            title={s.title}
            onclick={() => {
              focusIdx = i;
              if (descargarSolo) void encolar(s);
              else void playFrom(i, true);
            }}
            onmouseenter={() => (focusIdx = i)}
          >
            <span class="sp-q sp-q-{s.quality}">{QLABEL[s.quality] || "—"}</span>
            <div class="sp-mid">
              <!-- Nivel 1, grande: lo que decide (idioma · peso · si abre ya). -->
              <span class="sp-linea1">
                <span class="sp-idioma sp-idioma-{idi.cls}">{idi.txt}{#if idi.nota}<small> {idi.nota}</small>{/if}</span>
                {#if s.size_bytes}<span>{fmtSize(s.size_bytes)}</span>{/if}
                {#if estado}<span class="sp-estado">{estado}</span>{/if}
              </span>
              <!-- Nivel 2, chico: avisos (máx. 3), técnica y proveedor. -->
              <div class="sp-chips">
                {#each avisos as a}<span class={a.cls} title={a.title}>{a.txt}</span>{/each}
                {#if esPack(s, kind)}<span class="sp-chip" title="Trae la temporada entera: el peso es el del pack, no el del capítulo">📦 Pack</span>{/if}
                {#each tecnicaFila(s) as c}<span class="sp-chip">{c}</span>{/each}
                <span class="sp-prov" title={s.source}>{nombreProveedor(s.source)}</span>
              </div>
              {#if verInfo}<span class="sp-title" class:abierto={focusIdx === i}>{s.title}</span>{/if}
            </div>
            <span class="sp-meta">
              {#if s._count && s._count > 1}
                <span
                  class="sp-dupe"
                  role="button"
                  tabindex="-1"
                  title="Ver las versiones parecidas (tecla V)"
                  onclick={(e) => { e.stopPropagation(); desapilar(s); }}
                  onkeydown={(e) => { if (e.key === "Enter") { e.stopPropagation(); desapilar(s); } }}
                >+{s._count - 1} {s._count - 1 === 1 ? "parecida" : "parecidas"}</span>
              {/if}
              {#if semillasCuentan(s)}<span title="Gente compartiéndola">{s.seeders} 🌱</span>{/if}
            </span>
          </button>
        {/each}
      </div>

      <footer class="sp-foot">
        {#if WEB_PLAYER_ENABLED}
          <button
            data-nav
            class="sp-foot-btn"
            class:focused={focusIdx === webIdx}
            onclick={onWeb}
            onmouseenter={() => (focusIdx = webIdx)}
          >
            🌐 Ver en web
          </button>
        {/if}
        <button
          data-nav
          class="sp-foot-btn"
          class:focused={focusIdx === rebuscarIdx}
          onclick={rebuscar}
          onmouseenter={() => (focusIdx = rebuscarIdx)}
        >
          🔄 Rebuscar fuentes
        </button>
        <button
          data-nav
          class="sp-foot-btn"
          class:focused={focusIdx === backIdx}
          onclick={onClose}
          onmouseenter={() => (focusIdx = backIdx)}
        >
          ← Volver
        </button>
      </footer>
      <p class="sp-atajos">
        <b>Enter</b> {descargarSolo ? "bajar" : "descubrir"} · <b>↑↓</b> elegir{#if showTabs} · <b>←→</b> tipo{/if} · <b>L</b> idioma · <b>O</b> orden · <b>R</b> rebuscar · <b>I</b> {verInfo ? "ocultar nombre" : "nombre del archivo"}{#if view[focusIdx]?._variantes?.length} · <b>V</b> ver parecidas{/if}{#if cast.tv && !descargarSolo} · <b>T</b> TV o aquí{/if} · <b>Esc</b> volver
      </p>
    {/if}
  </div>
</div>

<style>
  /* Frame consistente con PlayMenu: fanart difuminado + scrim + glass. */
  .sp-root {
    position: fixed;
    inset: 0;
    z-index: 50;
    overflow: hidden;
    background: var(--fondo);
    color: var(--texto);
  }
  .sp-grupo {
    margin: 10px 4px 4px;
    color: #b59770;
    font-size: 12px;
    letter-spacing: 0.04em;
    text-transform: uppercase;
  }
  .sp-grupo.rec { color: #f3c489; font-weight: 600; }
  .sp-hint-back {
    position: absolute;
    top: 18px;
    right: 24px;
    color: var(--texto-4);
    font-size: 12px;
    z-index: 2;
  }
  .sp-content {
    position: relative;
    height: 100%;
    display: flex;
    flex-direction: column;
    padding: 30px 48px 36px;
  }
  .sp-head {
    display: flex;
    align-items: baseline;
    gap: 14px;
    margin-bottom: 18px;
  }
  .sp-title-h {
    margin: 0;
    font-size: 28px;
    font-weight: 700;
    color: #fff;
    text-shadow: 0 2px 16px rgba(0, 0, 0, 0.6);
  }
  .sp-sub {
    color: #b0b0ba;
    font-size: 13px;
    text-transform: uppercase;
    letter-spacing: 0.06em;
  }
  .sp-resumen { text-transform: none; letter-spacing: 0; color: var(--texto-4); }

  .sp-center {
    flex: 1;
    display: flex;
    flex-direction: column;
    align-items: center;
    justify-content: center;
    gap: 14px;
    color: var(--texto-2);
  }
  .sp-hint { color: var(--texto-4); font-size: 13px; }
  .sp-detalle { margin: -4px 0 0; color: #b9b9c6; font-size: 14px; }
  .sp-atajos { margin: 10px 0 0; color: var(--texto-4); font-size: 13px; }
  .sp-atajos b { color: var(--texto-suave); font-weight: 600; }
  /* Plan B: descarga local del torrent (debrid bloqueado por DMCA). */
  .sp-tor-head { margin: 0; font-size: 20px; font-weight: 700; color: var(--marca); }
  .sp-tor-why {
    margin: 0; max-width: 520px; text-align: center;
    color: #b9b9c6; font-size: 15px; line-height: 1.45;
  }
  .sp-tor-que {
    margin: -2px 0 0; max-width: 520px; text-align: center;
    color: var(--texto); font-size: 15px; line-height: 1.45;
  }
  /* Cuenta regresiva como barra que se vacía dentro del botón. */
  .sp-oferta-ver { position: relative; overflow: hidden; }
  .sp-oferta-cuenta {
    position: absolute; left: 0; top: 0; bottom: 0;
    background: rgba(243, 169, 81, 0.22);
    transition: width 1s linear;
  }
  .sp-oferta-txt { position: relative; }
  .sp-tor-line { margin: 0; color: #e6e6ea; font-size: 14px; }
  .sp-tor-meta { margin: 0; color: var(--texto-4); font-size: 12px; }
  .sp-tor-slow { margin: 6px 0 0; color: var(--marca); font-size: 13px; }
  .sp-desde-local {
    margin: 0; max-width: 460px; text-align: center;
    color: #cbb489; font-size: 12.5px; line-height: 1.45;
  }
  .sp-baja-hint {
    margin: 0 0 8px; color: var(--texto-4); font-size: 12px;
  }
  .sp-desde-disco {
    margin: 0; max-width: 460px; text-align: center;
    color: #8fe3a8; font-size: 12.5px; line-height: 1.45;
  }
  .sp-bar {
    width: min(420px, 70vw); height: 6px;
    background: var(--borde); border-radius: 3px; overflow: hidden;
  }
  .sp-bar-fill { height: 100%; background: var(--marca); transition: width .3s ease; }
  .sp-playing { margin: 0; font-size: 22px; font-weight: 700; color: var(--marca); }
  .sp-playing-title { margin: 0; color: var(--texto-2); font-size: 14px; max-width: 70%; text-align: center; }
  .sp-error { color: var(--error); font-size: 14px; margin: 0 0 12px; }

  .sp-list {
    flex: 1;
    overflow-y: auto;
    display: flex;
    flex-direction: column;
    gap: 8px;
    padding-right: 8px;
    scrollbar-color: #3a3a4a transparent;
  }
  .sp-row {
    display: flex;
    align-items: center;
    gap: 14px;
    width: 100%;
    text-align: left;
    background: rgba(20, 20, 28, 0.62);
    backdrop-filter: blur(8px);
    -webkit-backdrop-filter: blur(8px);
    border: 2px solid rgba(255, 255, 255, 0.1);
    border-radius: 12px;
    padding: 12px 16px;
    cursor: pointer;
    color: inherit;
    transition: border-color 0.12s, background 0.12s, transform 0.12s;
  }
  .sp-row.focused {
    border-color: var(--marca);
    background: rgba(243, 169, 81, 0.16);
    transform: translateX(4px);
  }
  /* Fuente que ya se vio y se cambió desde el reproductor: se atenúa para no
     volver a caer en la misma, pero sigue elegible. */
  .sp-row.probada {
    opacity: 0.55;
  }
  .sp-row.probada.focused {
    opacity: 1;
  }
  .sp-probada {
    font-size: 11px;
    font-weight: 700;
    color: #e0c08a;
    background: #33291c;
    border: 1px solid #6b5227;
    padding: 2px 7px;
    border-radius: 5px;
  }
  .sp-q {
    flex: none;
    min-width: 54px;
    text-align: center;
    font-weight: 700;
    font-size: 12px;
    padding: 5px 8px;
    border-radius: 6px;
    background: var(--borde);
    color: var(--texto-suave);
  }
  .sp-q-p2160 { background: #3a2a4a; color: #d9b8ff; }
  .sp-q-p1080 { background: #1f3a2a; color: #9be38a; }
  .sp-q-p720 { background: #2a3340; color: #9bc4e3; }
  .sp-mid {
    flex: 1;
    min-width: 0;
    display: flex;
    flex-direction: column;
    gap: 5px;
  }
  .sp-linea1 {
    display: flex;
    flex-wrap: wrap;
    align-items: baseline;
    gap: 4px 14px;
    color: #f0f0f4;
    font-size: 17px;
    font-weight: 600;
  }
  .sp-idioma { color: var(--texto); }
  .sp-idioma-ok { color: #8fe3a8; }
  .sp-idioma-no { color: #ffb0a0; }
  .sp-idioma-nada { color: var(--texto-4); }
  .sp-idioma small { font-size: 0.78em; color: var(--texto-4); font-weight: 400; }
  .sp-estado { color: var(--amarillo); font-size: 15px; }
  /* El nombre del release: una línea apagada; entero en la fila enfocada. */
  .sp-title {
    color: var(--texto-4);
    font-size: 12.5px;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .sp-title.abierto {
    white-space: normal;
    word-break: break-all;
    color: var(--texto-2);
  }
  .sp-chips { display: flex; flex-wrap: wrap; gap: 5px; align-items: center; }
  .sp-chip {
    font-size: 11px;
    font-weight: 600;
    color: #c0c0c8;
    background: rgba(255, 255, 255, 0.08);
    border: 1px solid rgba(255, 255, 255, 0.12);
    padding: 2px 7px;
    border-radius: 5px;
  }
  /* Copia ya bajada: verde, el único chip que promete cero espera. */
  .sp-en-disco {
    font-size: 11px;
    font-weight: 700;
    color: #8fe3a8;
    background: #102417;
    border: 1px solid #27512f;
    padding: 2px 7px;
    border-radius: 5px;
  }
  .sp-cached {
    font-size: 11px;
    font-weight: 700;
    color: #ffd76b;
    background: #2e2410;
    border: 1px solid #5a4520;
    padding: 2px 7px;
    border-radius: 5px;
  }
  .sp-tabs {
    display: flex;
    align-items: center;
    gap: 8px;
    margin-bottom: 10px;
    flex-wrap: wrap;
  }
  .sp-tab {
    font-size: 12.5px;
    font-weight: 600;
    color: #c0c0c8;
    background: rgba(255, 255, 255, 0.06);
    border: 1px solid rgba(255, 255, 255, 0.14);
    padding: 5px 12px;
    border-radius: 999px;
    cursor: pointer;
  }
  .sp-tab.on {
    color: #0d1b12;
    background: #8ce0a6;
    border-color: #8ce0a6;
  }
  .sp-tab-n {
    opacity: 0.65;
    font-weight: 700;
    margin-left: 2px;
  }
  .sp-tab-sep { width: 1px; align-self: stretch; background: rgba(255, 255, 255, 0.14); margin: 0 4px; }
  .sp-tab kbd {
    font: inherit;
    font-size: 10.5px;
    padding: 0 5px;
    margin-left: 4px;
    border: 1px solid rgba(255, 255, 255, 0.2);
    border-radius: 4px;
    opacity: 0.75;
  }
  .sp-hardsub {
    font-size: 11px;
    font-weight: 700;
    color: #b6f0c2;
    background: #12301b;
    border: 1px solid #2c5a38;
    padding: 2px 7px;
    border-radius: 5px;
  }
  /* Veredicto de la inspección real de pistas (ffprobe). */
  .sp-es-ok {
    font-size: 11px;
    font-weight: 700;
    color: #8ad1ff;
    background: #102230;
    border: 1px solid #2a4a62;
    padding: 2px 7px;
    border-radius: 5px;
  }
  .sp-es-no {
    font-size: 11px;
    font-weight: 700;
    color: #ff9a9a;
    background: #2b1414;
    border: 1px solid #5a2a2a;
    padding: 2px 7px;
    border-radius: 5px;
  }
  .sp-pref {
    font-size: 11px;
    font-weight: 700;
    color: #9be38a;
    background: #14271a;
    border: 1px solid #2f5a3a;
    padding: 2px 7px;
    border-radius: 5px;
  }
  .sp-prov {
    font-size: 11px;
    color: var(--texto-4);
    text-transform: uppercase;
    letter-spacing: 0.04em;
  }
  .sp-meta {
    flex: none;
    display: flex;
    flex-direction: column;
    align-items: flex-end;
    gap: 3px;
    color: var(--texto-3);
    font-size: 12.5px;
    font-variant-numeric: tabular-nums;
  }
  .sp-dupe {
    background: var(--marca);
    color: #1a1208;
    border-radius: 5px;
    padding: 1px 6px;
    font-weight: 700;
    font-size: 11px;
    cursor: pointer;
    white-space: nowrap;
  }

  .sp-foot { display: flex; gap: 10px; margin-top: 16px; }
  .sp-dest {
    margin-left: auto;
    display: inline-flex;
    align-items: center;
    gap: 8px;
    background: rgba(20, 20, 28, 0.62);
    border: 1px solid rgba(255, 255, 255, 0.14);
    color: var(--texto-2);
    border-radius: 999px;
    padding: 6px 12px;
    font-size: 12.5px;
    cursor: pointer;
  }
  .sp-dest.tv {
    border-color: var(--marca);
    color: #fff;
    background: rgba(243, 169, 81, 0.16);
  }
  .sp-dest kbd {
    font: inherit;
    font-size: 11px;
    color: #8a8a96;
    border: 1px solid #3a3a46;
    border-radius: 4px;
    padding: 0 5px;
  }
  .sp-cast-bar {
    width: min(460px, 80vw); height: 10px; padding: 0; border: 0;
    display: block; cursor: pointer;
  }
  .sp-tv-avisos {
    margin: 2px 0 6px; max-width: 520px; padding-left: 1.2em;
    text-align: left; color: var(--texto-4); font-size: 13px; line-height: 1.5;
  }
  .sp-cast-btns {
    display: flex;
    flex-wrap: wrap;
    justify-content: center;
    gap: 10px;
    max-width: 720px;
  }
  /* Lista de subtítulos: una columna con scroll, los nombres de release son largos. */
  .sp-cast-btns.sp-cast-subs {
    flex-direction: column;
    flex-wrap: nowrap;
    align-items: stretch;
    width: min(720px, 90vw);
    max-height: 46vh;
    overflow-y: auto;
    padding: 4px;
  }
  .sp-cast-subs .sp-foot-btn {
    text-align: left;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
    flex-shrink: 0;
  }
  .sp-foot-btn {
    background: rgba(20, 20, 28, 0.62);
    backdrop-filter: blur(8px);
    -webkit-backdrop-filter: blur(8px);
    border: 2px solid rgba(255, 255, 255, 0.12);
    color: var(--texto-suave);
    border-radius: 10px;
    padding: 11px 18px;
    cursor: pointer;
    font-size: 13.5px;
  }
  .sp-foot-btn.focused {
    border-color: var(--marca);
    background: rgba(243, 169, 81, 0.16);
    color: #fff;
  }
</style>
