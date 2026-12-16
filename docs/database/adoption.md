# Adoption de l’historique PostgreSQL

## Ce que le migrateur vérifie

Le verrou consultatif de session 86302003 couvre la détection, les réparations,
les migrations et leur validation. L’historique `public.histae_migration` est
réservé au migrateur. Chaque ligne contient la version, le SHA-256 du SQL
embarqué et la date d’application. Le registre accepte uniquement un préfixe
ordonné du manifeste compilé. Une version future, un trou, une empreinte
modifiée ou une table d’historique vide bloquent le démarrage du migrateur.

| Version | Effet |
|---|---|
| 1 | Socle historique, SHA-256 de 001, d’un saut de ligne et de 002. Les deux fichiers forment un seul lot. |
| 3 | `document_confirmed` initialisé à faux et `legal_publication` pour coordonner les versions. |
| 4 | Invalidation transactionnelle des conversations par cinq triggers. |
| 5 | `005_consistency.sql` impose la publication explicite des éditions pour les accords versionnés, ajoute `require_explicit`, la table `realtime_loss` et quatre triggers de cohérence. |

Ne plus éditer ces migrations une fois déployées. Ajouter les futures versions
au manifeste, avec leur contrôle final et un test de reprise. Les scripts 000
et de suppression ne font jamais partie des migrations de l’application.

- Base vide avec rôles installés via 000, le migrateur installe 001 et 002
  avec `histae.seed_fake_users=off`, contrôle le catalogue puis ajoute les
  évolutions dans la même transaction.
- Base historique sans registre, le migrateur vérifie les objets connus.
  Il répare séparément certains index par `CONCURRENTLY`, puis complète
  la variante historique sans rétention de localisation. Il compare le
  catalogue à celui de PostgreSQL 18 de référence, avec les colonnes,
  contraintes, index, fonctions `fct_*`, triggers et vues. Il contrôle
  quatre extensions, les deux plans et huit fonctionnalités, les rôles
  d’exécution et des privilèges sensibles. Ce contrôle ne compare pas chaque
  ligne de traduction ni l’intégralité des ACL. Aucun rejeu du catalogue.
  PostgreSQL 18 peut regrouper autrement les conditions `AND` après
  `pg_dump` et `pg_restore`. Deux empreintes complètes supplémentaires sont
  reconnues pour la contrainte de longueur de l’identifiant WebAuthn et le
  prédicat de latitude de l’index géographique de découverte. Les autres
  définitions restent contrôlées et les sommes des migrations restent strictes.
- Base avec registre, les migrations connues sont ignorées après contrôle
  de leurs empreintes. Des contrôles de présence et de privilèges complètent
  la vérification à l’ouverture des connexions applicatives. Les sommes de
  contrôle des migrations ne détectent pas toute modification manuelle ultérieure.

Les index concurrents sont indépendants du rollback SQL. Une réparation
peut subsister si le contrôle final refuse la base. Un index invalide connu
est reconstruit au prochain lancement. Un écart hors de cette liste doit
faire l’objet d’une analyse sur copie. Ne pas forcer de ligne dans le registre.

## Répétition locale sur une sauvegarde existante

Utiliser une machine de test autorisée, avec Docker local sur disque chiffré.
Prévoir la place pour la base décompressée, ses index et son journal WAL.
Choisir une archive de confiance `pg_dump -Fc` complète, avec propriétaires et
droits, sans registre ou au niveau 4 ou 5. Conserver cette archive hors du dépôt et du
contexte de build. Ne pas copier le fichier `.env` de production.
Si `phone_blocklist_control` contient déjà une empreinte, disposer de la
`PHONE_HASH_KEY` d’origine via le coffre de sauvegarde sur une machine
autorisée à la manipuler. Saisir uniquement sa valeur dans l’invite masquée
du script, sans guillemets. La clé est transmise sur l’entrée standard
du conteneur de migration. Ne jamais la mettre dans une commande, un fichier
de test, les journaux ou la conversation. Sans cette clé, interrompre le test
plutôt que de modifier ou de supprimer l’empreinte.

Depuis la racine du dépôt cible, dans le même terminal Bash, exécuter chaque
étape après réussite de la précédente. Les images ne sont pas taguées.

```bash
LOCAL=(sudo docker --host unix:///var/run/docker.sock)
PG=$("${LOCAL[@]}" build --quiet docker/postgres)
API=$("${LOCAL[@]}" build --quiet .)
sudo bash scripts/verify-migration-copy.sh --fixture "$PG" "$API"

DUMP="$HOME/histae-backups/avant-migration.dump"
test -s "$DUMP" && sudo bash scripts/verify-migration-copy.sh "$DUMP" "$PG" "$API"
```

Le [script](../../scripts/verify-migration-copy.sh) crée un PostgreSQL sans
réseau externe ni port publié. Le migrateur partage uniquement son réseau
isolé. Les identifiants de connexion PostgreSQL sont temporaires. Aucun worker, fournisseur ou service
applicatif n’est lancé. Le premier essai génère une archive fictive contenant
un accord historique. Le second lit l’archive indiquée, sans la modifier.

La restauration transactionnelle conserve les propriétaires et ACL. Le script
contrôle le niveau du registre quand il existe, vérifie le propriétaire de `user_account`,
compare les comptages des tables historiques avant et après chacun des deux
passages, puis contrôle versions, empreintes, dates du registre, triggers et
absence de preuve explicite fabriquée. Si le contrôle des numéros ne comportait
aucune empreinte, la seule variation attendue est son initialisation à une
ligne avec une clé aléatoire sur la copie jetable. Les comptages ne comparent pas chaque
valeur métier. Le test ne valide ni le stockage objet ni les accès TLS réels.
Sur une archive versionnée, le script compare aussi les anciennes lignes du
registre, les empreintes des preuves regroupées par type, version, langue, choix
et confirmation, les publications et le nombre de révisions. Pour simuler
l’évolution depuis 004, fournir également l’identifiant complet d’une image
locale de confiance contenant le migrateur précédent, dans `API_V4`.

```bash
sudo bash scripts/verify-migration-copy.sh --fixture-v4 "$PG" "$API" "$API_V4"
```

Le conteneur temporaire et son volume anonyme sont supprimés à la sortie.
Après une interruption brutale de l’hôte, vérifier leur suppression à partir
de l’identifiant affiché. En cas d’écart, interrompre la livraison.

## Recette puis livraison

Répéter cette procédure en staging avant toute fenêtre de production.
Le script précédent détruit sa copie jetable. Pour tester les services,
restaurer une autre copie isolée. Un succès sur les fixtures ne valide pas
une sauvegarde réelle.

1. Relever les images par empreinte, le registre, les extensions PostgreSQL 18/PostGIS, les rôles et les quatre éditions validées. Prévoir espace, délai et responsables de reprise. Aucun nouveau paramètre `.env`.
2. Sauvegarder la base avec propriétaires et droits, les objets privés et les clés associées. Chiffrer hors hôte et consigner les sommes de contrôle. Voir [sauvegarde et restauration](database.md#sauvegarde-et-restauration).
3. Vérifier les sommes et le catalogue par `pg_restore --list`, puis tester une restauration complète avec le script ci-dessus. La liste seule ne prouve pas la restaurabilité.
4. Restaurer en staging avec les rôles d’origine et les mêmes extensions. Bloquer les sorties vers les fournisseurs, désactiver les tâches et utiliser des comptes de recette.
5. Suspendre les écritures, l’ancienne API, les workers et tâches planifiées. En production, prendre une sauvegarde finale après cette suspension. Exécuter le migrateur cible sous `histae_migrate`, puis une seconde fois en staging. Mesurer attente des verrous et durée.
6. Contrôler le registre et les triggers avec les requêtes ci-dessous. Attendre les versions 1, 3, 4 et 5, les mêmes empreintes historiques, puis un registre identique au second passage. `processed_count=1` indique une installation initiale, 0 une adoption ou une mise à niveau.
7. Comparer les comptages, les preuves témoins et les droits des rôles. Contrôler également les objets référencés. Ne jamais lancer les tests destructifs de schéma sur cette copie ni sur la base de production.
8. Vérifier et publier les quatre éditions selon la procédure suivante. Comparer les versions et traductions réellement proposées par chaque instance. Ne pas supposer que les lignes préexistantes, potentiellement créées par un premier accord en 003, ont été approuvées.
9. Démarrer l’API cible sans trafic public, puis son worker compatible. Garder les tâches et sorties réelles coupées en staging. Une ancienne version pourrait mal interpréter les invalidations.
10. En staging, tester sur comptes fictifs les contrats de consentement valide, conflit 409, retrait, pagination, reconnexion SSE et relecture des droits. En production, limiter le contrôle à des lectures autorisées et aux sondes.
11. Contrôler `/health/live`, `/health/ready`, les métriques du relais Valkey, les délais de file et les échecs définitifs. Réouvrir le trafic et reprendre les tâches seulement si les contrôles sont conformes.
12. Arrêter en cas d’écart de schéma, empreinte, droits, preuves, éditions, délai excessif ou échec de sonde. Garder le trafic fermé. Comparer le catalogue historique à `db/baseline_catalog.sql` avant 003 sur une copie avec `SET search_path=public,pg_catalog`. Ne jamais forcer le registre.
13. Avant commit, corriger la cause et relancer après inspection des index. Après commit, privilégier un correctif en avant. Si une restauration s’impose, conserver l’état en échec, restaurer sur une cible séparée et réconcilier achats, effacements et objets depuis la sauvegarde. Répéter les contrôles avant bascule. Aucun retour arrière automatique.

```sql
SELECT version, checksum, applied_at FROM public.histae_migration ORDER BY version;
SELECT tgfoid::regprocedure, count(*) FROM pg_trigger
WHERE tgenabled='O' AND tgfoid IN (
 'public.fct_invalidate_conversations()'::regprocedure,
 'public.fct_invalidate_subscription()'::regprocedure,
 'public.fct_mark_realtime_loss()'::regprocedure)
GROUP BY tgfoid; -- respectivement 5, 3 et 1
SELECT consent_type,document_version,require_explicit
FROM public.legal_publication ORDER BY consent_type;
```

## Publication des éditions par le propriétaire

La migration ne crée aucune édition et ne réécrit aucune preuve. Le catalogue
de configuration fournit les textes et langues proposés. PostgreSQL arbitre
l’édition autorisée. Sans publication, un accord explicite reçoit 409 même
si la readiness est verte. Les lectures, retraits légitimes et autres routes
restent disponibles. Ne pas modifier le catalogue en cours de déploiement
avec plusieurs versions actives.

Depuis la racine, dans le terminal où le tableau Compose de la pile cible
est défini, ouvrir psql via le socket du conteneur. Exemple pour la pile
de développement. Pour une autre pile, utiliser uniquement le tableau
Compose vérifié pour cette pile lors de la fenêtre prévue.

```bash
"${DEV[@]}" exec postgres sh -ec 'exec psql -X -U histae_migrate -d "$POSTGRES_DB"'
```

Sous `histae_migrate`, fournir à psql les valeurs approuvées des paramètres
`TERMS_OF_SERVICE_VERSION`, `PRIVACY_POLICY_VERSION`,
`SENSITIVE_DATA_CONSENT_VERSION` et `LOCATION_CONSENT_VERSION` dans les
variables correspondantes ci-dessous. Vérifier le résultat avant reprise.
Une mise à jour conserve le mode strict déjà choisi pour chaque document.

```sql
\set ON_ERROR_STOP on
\prompt 'Version des CGU > ' terms_version
\prompt 'Version de la notice de confidentialité > ' privacy_version
\prompt 'Version du consentement sensible > ' sensitive_version
\prompt 'Version du consentement localisation > ' location_version
BEGIN;
INSERT INTO public.legal_publication(consent_type,document_version) VALUES
 ('location_consent', :'location_version'),
 ('privacy_notice_acknowledgement', :'privacy_version'),
 ('sensitive_data_consent', :'sensitive_version'),
 ('terms_of_service_acceptance', :'terms_version')
ON CONFLICT(consent_type) DO UPDATE SET document_version=excluded.document_version;
COMMIT;
```

Pour tout changement de contenu ou de traduction, publier une nouvelle version.
Le serveur ne vérifie ni l’empreinte des pages distantes ni leur lecture.
Le contrôle du catalogue et des traductions reste humain.

Après décision du propriétaire et [recette mobile](../api/mobile-transition.md),
le passage au mode strict s’effectue par type sous le même rôle. Exemple
pour une édition déjà publiée. Exiger une ligne en retour. Pour rétablir
la compatibilité, reprendre la même requête avec `false`. Ne pas supprimer
la publication et ne jamais mettre à jour les accords historiques.

```sql
UPDATE public.legal_publication SET require_explicit=true
WHERE consent_type='location_consent' AND document_version=:'location_version'
RETURNING consent_type,document_version,require_explicit;
```
