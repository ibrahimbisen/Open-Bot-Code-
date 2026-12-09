import type { TranslatedLocale } from "./locale";
import type { PartialTranslation } from "./message";
import { type AppMobileMessages, enMobile } from "./messages/en/mobile";

export function mobileCatalog(locale: TranslatedLocale): PartialTranslation<AppMobileMessages> {
  switch (locale) {
    case "en":
      return enMobile;
    case "ru": {
      const catalog: typeof import("./messages/ru/mobile") = require("./messages/ru/mobile");
      return catalog.ruMobile;
    }
    case "tr": {
      const catalog: typeof import("./messages/tr/mobile") = require("./messages/tr/mobile");
      return catalog.trMobile;
    }
  }
}
