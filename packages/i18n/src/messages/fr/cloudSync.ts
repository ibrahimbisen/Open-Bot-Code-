import type { PartialTranslation } from "../../message";
import type { messages as source } from "../en/cloudSync";

export const messages = {
  "cloudSync.title": "Cloud Sync",
  "cloudSync.description": "Connectez-vous à votre serveur Cloud Sync pour utiliser vos fichiers dans OpenBot Code.",
  "cloudSync.loadFailed": "OpenBot Code n’a pas pu lire l’état de Cloud Sync.",
  "cloudSync.actionFailed": "L’action Cloud Sync a échoué.",
  "cloudSync.address.title": "Adresse du serveur",
  "cloudSync.address.description": "L’adresse de votre serveur Cloud Sync (Nextcloud).",
  "cloudSync.address.placeholder": "https://cloud.example.com",
  "cloudSync.account.title": "Compte",
  "cloudSync.account.description": "Votre navigateur ouvre la page de connexion du serveur.",
  "cloudSync.account.waiting": "Terminez la connexion dans votre navigateur.",
  "cloudSync.account.signedIn": "Connecté en tant que {account}.",
  "cloudSync.account.expired": "Le serveur a refusé la connexion enregistrée. Reconnectez-vous.",
  "cloudSync.signIn": "Se connecter",
  "cloudSync.signOut": "Se déconnecter",
  "cloudSync.cancel": "Annuler",
} as const satisfies PartialTranslation<typeof source>;
