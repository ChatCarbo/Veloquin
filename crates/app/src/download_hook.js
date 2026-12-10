// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.
//
// Script injecté au début de chaque page Servo (voir page_files.rs).
//
// Servo 0.8 ignore l'attribut `download` des liens : il navigue vers
// l'adresse et affiche le fichier (image, texte, CSV) ou une page vide
// (adresses `blob:` fabriquées par JavaScript). Ce script attrape ces liens
// et passe le fichier à Veloquin :
//
// - adresse http(s) : Veloquin la retélécharge lui-même ;
// - adresse `blob:` ou `data:` : le contenu est lu ici et envoyé par
//   morceaux en base64.
//
// Le canal est `console.log`, que Servo transmet à l'application. Chaque
// message commence par un jeton tiré au hasard à chaque lancement, gardé
// dans cette fermeture : la page ne peut pas le lire. Les fonctions
// utilisées sont capturées avant que la page ne puisse les remplacer.
(() => {
  "use strict";
  const PREFIX = "__VELOQUIN_PREFIX__";
  const log = console.log.bind(console);
  const stringify = JSON.stringify;
  const toBase64 = window.btoa.bind(window);
  const fromCharCode = String.fromCharCode;
  const apply = Reflect.apply;
  const hasAttribute = Element.prototype.hasAttribute;
  const getAttribute = Element.prototype.getAttribute;
  const closest = Element.prototype.closest;
  const AnchorElement = HTMLAnchorElement;
  const BlobType = Blob;
  const slice = Blob.prototype.slice;
  const realFetch = window.fetch.bind(window);
  const session = Math.random().toString(36).slice(2);
  const objectUrls = new Map();
  const createObjectURL = URL.createObjectURL;
  const revokeObjectURL = URL.revokeObjectURL;
  const originalClick = HTMLAnchorElement.prototype.click;
  const originalDispatch = EventTarget.prototype.dispatchEvent;
  // 768 Kio lus à la fois, soit 1 Mio de base64 par message.
  const CHUNK = 768 * 1024;
  const MAX = 100 * 1024 * 1024;
  let next = 0;

  const send = (message) => log(PREFIX + stringify(message));

  // On garde le Blob derrière chaque adresse `blob:` : beaucoup de pages
  // révoquent l'adresse juste après le clic, avant qu'on ait pu la lire.
  URL.createObjectURL = function (object) {
    const url = apply(createObjectURL, URL, [object]);
    if (object instanceof BlobType) {
      objectUrls.set(url, object);
    }
    return url;
  };
  URL.revokeObjectURL = function (url) {
    objectUrls.delete(url);
    return apply(revokeObjectURL, URL, [url]);
  };

  // Servo 0.8 n'a pas la propriété `a.download` : `a.download = "x.csv"`
  // crée une simple propriété JavaScript, sans l'attribut. On regarde les
  // deux.
  const hasIdl = "download" in HTMLAnchorElement.prototype;
  const hasOwn = Object.prototype.hasOwnProperty;
  const downloadName = (anchor) => {
    if (apply(hasAttribute, anchor, ["download"])) {
      return apply(getAttribute, anchor, ["download"]) || "";
    }
    if (!hasIdl && apply(hasOwn, anchor, ["download"])) {
      const value = anchor.download;
      return value === undefined || value === null ? "" : String(value);
    }
    return null;
  };

  const wanted = (anchor) => {
    if (!(anchor instanceof AnchorElement)) {
      return null;
    }
    const name = downloadName(anchor);
    if (name === null) {
      return null;
    }
    const href = anchor.href;
    if (!href) {
      return null;
    }
    const colon = href.indexOf(":");
    return {
      href,
      scheme: colon > 0 ? href.slice(0, colon).toLowerCase() : "",
      name,
    };
  };

  const encode = (bytes) => {
    let binary = "";
    for (let offset = 0; offset < bytes.length; offset += 0x8000) {
      binary += apply(fromCharCode, null, bytes.subarray(offset, offset + 0x8000));
    }
    return toBase64(binary);
  };

  const transfer = async (id, link, blob) => {
    try {
      if (!blob) {
        blob = await (await realFetch(link.href)).blob();
      }
      if (blob.size > MAX) {
        send({ t: "fail", id, name: link.name, why: "size" });
        return;
      }
      send({ t: "begin", id, name: link.name, type: blob.type || "", size: blob.size });
      for (let offset = 0; offset < blob.size; offset += CHUNK) {
        const part = apply(slice, blob, [offset, offset + CHUNK]);
        send({ t: "chunk", id, data: encode(new Uint8Array(await part.arrayBuffer())) });
      }
      send({ t: "end", id });
    } catch (error) {
      send({ t: "fail", id, name: link.name, why: String(error) });
    }
  };

  // `true` si le lien est pris en charge (la navigation doit être annulée).
  const take = (anchor) => {
    const link = wanted(anchor);
    if (!link) {
      return false;
    }
    if (link.scheme === "http" || link.scheme === "https") {
      send({ t: "link", url: link.href, name: link.name });
      return true;
    }
    if (link.scheme === "blob" || link.scheme === "data") {
      next += 1;
      // Le Blob est pris tout de suite, avant une éventuelle révocation.
      transfer(session + "-" + next, link, objectUrls.get(link.href));
      return true;
    }
    return false;
  };

  // Lien dans la page : en dernier, pour laisser la page annuler le clic
  // elle-même (application qui gère ses liens).
  window.addEventListener("click", (event) => {
    if (event.defaultPrevented || event.button !== 0) {
      return;
    }
    const start = event.target instanceof Element ? event.target : null;
    const anchor = start && apply(closest, start, ["a[href]"]);
    if (anchor && take(anchor)) {
      event.preventDefault();
    }
  });

  // Lien fabriqué en JavaScript et jamais inséré dans la page (FileSaver,
  // exports CSV) : son clic n'atteint pas `window`.
  HTMLAnchorElement.prototype.click = function () {
    if (!this.isConnected && take(this)) {
      return;
    }
    return apply(originalClick, this, []);
  };
  EventTarget.prototype.dispatchEvent = function (event) {
    if (
      this instanceof AnchorElement &&
      !this.isConnected &&
      event &&
      event.type === "click" &&
      take(this)
    ) {
      return false;
    }
    return apply(originalDispatch, this, [event]);
  };
})();
