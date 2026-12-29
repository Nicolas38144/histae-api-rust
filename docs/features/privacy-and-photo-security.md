# Confidentialité de la localisation et capacité photo

[Index](../README.md) · [Contrat HTTP](../api/http-contract.md) · [Tests](../../tests/README.md)

## Localisation

Le serveur valide les bornes géographiques, puis remplace les coordonnées par le centre d’une zone :
bandes de latitude de 0,05 degré, secteurs de longitude d’environ 5 km ou plus adaptés à la latitude,
et une seule zone par calotte polaire. Les valeurs stockées sont stables et normalisées à six décimales.
La précision de représentation numérique ne correspond pas à une précision GPS : aucun déplacement
à l’intérieur d’une zone ne modifie son centre. Un bruit aléatoire différent à chaque réponse permettrait
au contraire de moyenner les observations ; ce mécanisme n’en ajoute pas.

Le feed utilise ces centres pour le classement et applique le plus petit rayon des deux comptes à
la distance entre leurs centres de zone. Près d’une frontière, ce filtre peut inclure ou exclure
des personnes qu’un calcul GPS traiterait différemment. `distance_km` est arrondi par paliers de
5 km, avec un minimum de 5 km. Des observations répétées de la distance, de la visibilité ou de
l’ordre des profils peuvent renseigner sur une zone approximative. Des informations externes peuvent
affiner cette déduction. Une zone reste une donnée personnelle. L’API expose seulement le palier
de distance, sans centre, coordonnées GPS ni heure du dernier envoi du candidat.

Une nouvelle zone peut être enregistrée toutes les cinq minutes. La décision est atomique, partagée entre
instances par PostgreSQL ; les actualisations dans la même zone ne repoussent pas le prochain changement.
Ce contrôle limite les changements rapides, sans constituer une preuve de localisation réelle.

Le retrait du consentement supprime la présence et son compteur de changements. Le délai de cinq minutes
est un frein par présence, pas une protection anti-fraude persistante après retrait/réactivation ; la
minimisation des coordonnées protège aussi ce cas.

### Fraîcheur, découverte et purge

| Depuis le dernier envoi accepté | État du compte | Découverte |
| --- | --- | --- |
| Moins de 1 h | `recent` | Zone utilisable |
| De 1 h incluse à moins de 24 h | `valid_zone` | Zone utilisable |
| Dès 24 h | `expired` tant que la ligne existe | Nouvelle actualisation requise |

Ces seuils sont les valeurs par défaut. La fraîcheur décrit l’âge du dernier envoi. Le demandeur
et le candidat utilisent leur dernière zone tant qu’elle est valide. Une nouvelle actualisation
volontaire recalcule les échéances depuis l’heure du serveur. L’API conserve les contrôles de
consentement, pause, compte actif, photo, compatibilité, blocage et choix précédents.
Les positions d’origine sont réduites immédiatement aux centres de zone. Seule la dernière zone
est conservée par compte.

Les requêtes SQL excluent les zones dont l’échéance est passée, même si une tâche a échoué.
La maintenance supprime les lignes par lots au seuil de conservation. Avec une tâche toutes les
cinq minutes et une file vide, la suppression intervient normalement au passage suivant l’échéance.
Les lignes verrouillées sont reprises lors d’un passage ultérieur. Une panne de maintenance ou une
file en retard peut prolonger la présence physique en base tandis que la zone reste inutilisable.
Après purge, l’état devient `missing`. Le retrait du consentement supprime la zone dans sa
transaction et le compte supprimé est exclu dès sa désactivation, puis anonymisé par le worker.

### Éligibilité des deux participants

Le feed et les swipes exigent les CGU et la notice de confidentialité en vigueur, en plus des accords sensibles et de localisation, pour les deux comptes. Le filtre précède la limite de page. La transaction de swipe vérifie de nouveau le candidat après attente des verrous et enregistre la décision, le match éventuel, ses deux états et ses notifications dans la même transaction. La diffusion temps réel suit la validation.

Une nouvelle édition ne supprime ni conversation ni donnée de profil. Le sexe présenté au partenaire est masqué tant que le consentement sensible est absent, retiré ou obsolète. Un retrait explicite efface le sexe et les préférences, ou la zone pour la localisation. Une réacceptation ne reconstitue pas les champs effacés.

### Contrat Flutter

La version actuelle de Flutter lit `presence_expires_at` pour armer son minuteur, vider les cartes
au seuil et réévaluer les prérequis. Cette clé porte désormais l’échéance de découverte, ce qui
permet de déployer l’API avant une mise à jour mobile. Le client accepte les champs JSON additionnels
et le code d’action `fresh_presence` reste compris. Une ancienne échéance déjà chargée peut conduire
à une relecture anticipée du statut.

Pour afficher le nouvel état, lire le champ facultatif `location` du
`GET /api/users/me/discovery-status`, puis conserver `presence_expires_at` comme repli lorsque
`location.discovery_until` est absent. À `location.fresh_until`, garder le feed disponible et
éventuellement afficher un libellé de zone récente ou dernière zone connue. À
`location.discovery_until`, invalider le feed et relire le statut. Pour `expired` ou `missing`,
proposer une actualisation volontaire avec `PATCH /api/users/me/presence`. Pour
`consent_required`, ouvrir le parcours de consentement avant l’actualisation.
`ready` et les autres actions continuent de piloter les étapes du profil. En cas de
`discovery_not_ready` ou de `discovery_candidate_not_found` sur une carte déjà livrée, rafraîchir le
statut ou le feed selon la réponse. Afficher `distance_km` comme une distance approximative entre
zones, sans heure ni position du candidat.

### Déploiement et exploitation

1. Appliquer le migrateur sur la base existante. Il ajoute un index GiST de découverte par construction
   concurrente et installe la fonction de rétention paramétrable. Les lignes et leur date d’origine
   sont reprises telles quelles.
2. Déployer l’API et la maintenance avec les mêmes durées. Vérifier `/health/ready`, le statut de
   découverte et le succès de la tâche de rétention. Les durées par défaut s’appliquent en l’absence
   des variables décrites dans la [configuration](../development/configuration.md).
3. En cas de rollback, redéployer l’API précédente. Son index et le marqueur de fraîcheur sont
   conservés. L’ancienne signature de rétention fonctionne avec les durées par défaut. Si la
   conservation est configurée à moins de 24 heures, garder la nouvelle maintenance avec ce réglage
   pendant le rollback. Un seuil de fraîcheur configuré à moins d’une heure peut avoir marqué des
   zones comme obsolètes plus tôt. Une actualisation les rend à nouveau utilisables. Réutiliser la
   base courante pour éviter de réintroduire des lignes périmées depuis une sauvegarde.

Suivre le taux de premiers feeds vides avec
`histae_discovery_empty_initial_pages_total / histae_discovery_initial_pages_total` sur une période,
et les profils par page avec `histae_discovery_profiles_total / histae_discovery_pages_total`.
Comparer la latence p95 de `GET /api/feed` et surveiller les échecs ou retards de rétention via
les métriques de maintenance. Ces compteurs ne contiennent ni données de compte, ni coordonnées.

Faire valider la description d’une zone utilisable jusqu’au seuil de découverte et le délai
opérationnel de purge. Les sauvegardes peuvent conserver des copies historiques selon leur politique
propre. Lors d’une restauration, exécuter la maintenance avant la réouverture et vérifier que
l’application de suppression des comptes reste cohérente avec les procédures de restauration.

## Conversion des photos

Chaque instance admet au plus cinq uploads actifs. Le convertisseur exécute une conversion à la fois
et admet au plus quatre demandes en attente. L’attente est limitée à cinq secondes, puis le traitement
à trente-cinq secondes. La réponse HTTP a un budget de douze secondes. À l’échéance, l’API renvoie
`503 photo_processing_unavailable` avec `Retry-After: 5` et laisse l’upload admis terminer ou nettoyer
sa réservation. Son créneau reste occupé jusqu’à la fin du traitement. Relire le profil ou reprendre
avec la même clé et le même fichier. Une erreur du convertisseur fait retirer sa réservation sans
remplacer la photo courante.
Compose lance le codec dans un conteneur sans réseau ni secrets. L’API lui transmet les octets via un
socket Unix monté en lecture seule. Le processus de décodage a sa propre limite de mémoire et peut être
tué à l’expiration du délai. Le lancement natif de développement filtre l’environnement du processus enfant.

## Liens photo et révocation

Les nouvelles URL S3 expirent après soixante secondes. Chaque URL signe aussi la surcharge
`response-cache-control=private, no-store`, appliquée aux objets anciens et nouveaux. Ce mécanisme de
surcharge est vérifié avec la version RustFS du manifeste de production.
Les nouveaux objets portent également cette politique dans leurs métadonnées.

Pour les photos de la liste des matchs, l’autorisation de signature est
évaluée lors d’une seconde lecture groupée des droits et des clés. Une clé
remplacée ou retirée à cet instant est écartée. Une modification ultérieure
peut encore intervenir entre cette vérification et la signature.

Après blocage, fin d’accès ou retrait d’une photo, une URL déjà obtenue peut encore fonctionner jusqu’à
son expiration, ou jusqu’à suppression de l’objet si elle intervient avant. La signature est vérifiée par S3. Une copie déjà téléchargée reste
chez son destinataire. Une URL expirée exige une nouvelle lecture autorisée. Le proxy
de stockage doit respecter la politique `private, no-store`.

## Exports

Compose utilise le volume disque `data-export-spool` pour `DATA_EXPORT_SPOOL_DIR`. Les fichiers ouverts
sont retirés du répertoire avant écriture sur Linux. Le noyau rend l’espace à la fermeture du fichier,
y compris à l’arrêt forcé du processus.

Réserver au moins `DATA_EXPORT_SPOOL_BYTES` (2 Gio par instance par défaut) sur le disque du volume.
Le paramètre borne la configuration de l’API. Il doit couvrir la concurrence multipliée par la taille
maximale d’un export assisté (1 Gio par défaut). Pour des réplicas partageant le même disque, prévoir le
budget de chaque instance. Un disque plein rend momentanément les exports indisponibles.
`DATA_EXPORT_DOWNLOAD_TIMEOUT` vaut cinq minutes par défaut et libère le créneau même si le client ne lit
plus la réponse. Une échéance dépassée interrompt le téléchargement. Le client peut le relancer.

Pour les deux parcours (autonome et assisté), `DATA_EXPORT_PREPARE_TIMEOUT` couvre la création
du fichier, la lecture paginée, la photo, la finalisation et l’écriture du journal. Valeur par
défaut 45 s, bornes 1 à 50 s. Le proxy de référence attend les en-têtes pendant 60 s,
le client Flutter pendant deux minutes. L’authentification et le contrôle de l’autorisation
assistée précèdent ce budget. Une expiration renvoie `503 data_export_unavailable` avant tout
envoi. SQLx annule la transaction abandonnée à la restitution de la connexion. Une opération
SQL déjà envoyée reste soumise au délai SQL et une opération disque commencée peut finir
en arrière-plan. Le délai de téléchargement démarre après journalisation. Le journal conserve
la trace d’accès même si le client se déconnecte. Vérifier séparément [la fin du flux](../operations/observability.md#stream-outcomes).

**Photo portable.** Par défaut `DATA_EXPORT_INCLUDE_PHOTO=false` conserve le contrat historique.
Une URL signée seule ne fournit plus la photo après son expiration. Une fois la diffusion de la copie
validée, activer `true` pour ajouter le champ racine facultatif `photo_webp_base64` au JSON.
Il contient uniquement le WebP traité de la photo prête du titulaire à la date de l’instantané.
Décoder en base64 standard dans un fichier privé. Aucune archive permanente supplémentaire
n’est stockée par l’API. Une copie enregistrée par le titulaire survit au retrait du compte.
Informer le titulaire de cette conséquence avant activation et vérifier les lecteurs déployés.

Le téléchargement privé a lieu après la transaction, avec contrôle du propriétaire dans la clé,
de la taille (500 000 octets), du format et des dimensions. Il ajoute au plus 666 668 caractères
base64, comptabilisés dans la limite JSON. Photo absente, champ absent. Un objet supprimé entre
l’instantané et la lecture, invalide ou inaccessible entraîne 503 et exige une nouvelle demande.
Un dépassement de la taille globale entraîne 413. Les URL de consultation restent valides 60 s.
