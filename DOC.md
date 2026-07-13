# Iris — Documentation

Iris est un outil d'analytics produit auto-hébergé : tu ajoutes un petit script sur ton
site, et tu obtiens un tableau de bord avec tout ce qui s'y passe (visites, clics,
erreurs, replay de sessions, tests A/B...) sans dépendre d'un service tiers.

## Installer le tracker sur un site

Ajoute deux lignes dans ta page :

```html
<script src="https://ton-serveur-iris/sdk/iris.js"></script>
<script>
  Iris.init({
    apiHost: "https://ton-serveur-iris",
    projectId: "mon-site",
    autocapture: true,
    sessionReplay: true,
  });
</script>
```

C'est tout. À partir de là, Iris enregistre automatiquement l'activité des visiteurs.

## Ce qui est suivi automatiquement

- **Pages vues** — chaque chargement de page, y compris la navigation dans une
  application une-seule-page (SPA) sans rechargement complet.
- **Clics** — sur les liens, boutons, et tout élément marqué manuellement.
- **Soumissions de formulaire.**
- **Sessions** — chaque visite est regroupée automatiquement ; une session expire
  après 30 minutes d'inactivité.
- **Navigateur, système d'exploitation, type d'appareil** — déduits automatiquement
  de la requête, sans rien demander au visiteur.
- **Pays, ville, coordonnées approximatives** — déduits de l'adresse IP, si une base
  GeoIP locale (MaxMind) est configurée sur le serveur. Sans elle, ces informations
  restent simplement vides ; aucune adresse IP n'est envoyée à un service tiers.
- **Provenance du trafic** — recherche organique, réseaux sociaux, référent direct,
  ou lien avec paramètres de campagne (UTM).
- **Clics de frustration ("rageclick")** — quand un visiteur clique plusieurs fois
  rapidement au même endroit, signe qu'un bouton ne répond pas comme attendu.
- **Position des clics sur la page** — de quoi construire une carte de chaleur.
- **Performance de la page** — temps d'affichage du contenu principal, stabilité
  visuelle pendant le chargement.
- **Erreurs JavaScript** — plantages et promesses non gérées, avec le message
  d'erreur, regroupés automatiquement par type d'erreur.

## Événements personnalisés

En plus du suivi automatique, on peut envoyer n'importe quel événement métier :

```js
Iris.capture("achat_termine", { montant: 49.90, produit: "abonnement-pro" });
Iris.identify("utilisateur-123", { email: "client@exemple.com" });
```

`identify` relie l'activité anonyme d'un visiteur à un compte utilisateur connu, et
permet d'enregistrer des informations sur cette personne (plan d'abonnement, rôle...).

## Replay de sessions

Iris peut enregistrer le déroulé visuel d'une visite : ce qui apparaît à l'écran,
les mouvements de souris, le défilement, et même le texte tapé dans les champs
(les mots de passe sont automatiquement masqués). Le tableau de bord permet ensuite
de rejouer une session comme une vidéo, avec un curseur qui suit les mouvements
réels et un bouton lecture qui respecte le rythme original de la visite. On peut
aussi avancer manuellement image par image.

## Statistiques et rapports

- **Entonnoirs de conversion** — voir combien de visiteurs franchissent chaque étape
  d'un parcours (ex : page produit → ajout au panier → achat) et où ils abandonnent.
- **Rétention** — quelle proportion des visiteurs revient après 1, 7, ou 30 jours.
- **Volumes d'événements** — quels événements se produisent le plus souvent.
- **Recherche libre** — pour les besoins avancés, une requête façon tableur peut être
  lancée directement sur les données d'événements (lecture seule, un site ne peut
  interroger que ses propres données).
- **Export CSV** — récupérer les événements bruts pour les analyser ailleurs.

## Fonctionnalités de croissance produit

- **Feature flags** — activer une fonctionnalité pour un pourcentage choisi des
  visiteurs (ex : 10% pour un test), de façon stable (le même visiteur voit toujours
  la même version).
- **Tests A/B** — répartir les visiteurs entre plusieurs variantes et mesurer
  laquelle convertit le mieux, avec un calcul de significativité statistique qui dit
  si la différence observée est fiable ou due au hasard.
- **Cohortes** — regrouper les visiteurs selon un comportement (ex : "a acheté le
  produit X") pour les analyser à part.
- **Groupes** — associer des visiteurs à une entité commune (une entreprise, une
  équipe) plutôt que de les analyser un par un.
- **Sondages** — afficher une petite question sur le site et recueillir les réponses.
- **Destinations (webhooks)** — envoyer automatiquement certains événements vers un
  autre outil (un système d'alerte, un CRM...) dès qu'ils se produisent.

## Ce qu'Iris n'est pas (pour l'instant)

- Pas de gestion de facturation ni de comptes multi-équipes avec permissions — c'est
  un outil pour une seule équipe/organisation, sans contrôle d'accès intégré.
- Le stockage est prévu pour un usage petit/moyen volume (jusqu'à plusieurs millions
  d'événements), pas pour l'échelle d'un très gros service analytics.
- Le replay reproduit fidèlement les changements de la page, mais pas au pixel près
  comme un enregistrement vidéo complet.

## Vie privée et sécurité

Comme Iris est auto-hébergé, les données ne quittent jamais le serveur qu'on
contrôle. Il n'y a en revanche pas de système de connexion/permissions intégré : le
serveur ne doit pas être exposé directement sur Internet sans ajouter une protection
d'accès devant (mot de passe, VPN, etc.).

La géolocalisation (pays/ville) fonctionne de la même façon : le serveur télécharge
automatiquement une base de données gratuite au démarrage (aucune inscription requise)
et la garde en local — l'adresse IP d'un visiteur n'est jamais transmise à un service
externe pour être localisée. Sans accès Internet au démarrage, la géolocalisation reste
simplement désactivée, le reste d'Iris continue de fonctionner normalement.

Par défaut, n'importe quel site connaissant l'identifiant d'un projet pourrait lui
envoyer des faux événements. Pour l'empêcher, on peut déclarer dans l'admin GraphQL
les domaines sur lesquels un projet est réellement installé (`upsertProject`) : une
fois ça fait, le serveur refuse les événements qui n'arrivent pas depuis un de ces
domaines. C'est le même principe que chez Plausible ou PostHog — ça bloque un site
tiers qui essaierait discrètement d'envoyer des statistiques au nom d'un autre site
depuis le navigateur d'un visiteur. Ce n'est pas un secret pour autant : quelqu'un qui
appelle directement le serveur (pas depuis un navigateur) peut toujours falsifier
l'en-tête d'origine s'il connaît déjà l'identifiant du projet et son domaine attendu.
