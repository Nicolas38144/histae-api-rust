-- Disposable fixture run by verify-continuation-postgres.py as histae_app.
BEGIN;
DO $$
DECLARE
    a uuid := '00000000-0000-4000-8000-000000000011';
    b uuid := '00000000-0000-4000-8000-000000000012';
    outsider uuid := '00000000-0000-4000-8000-000000000013';
    pair uuid := gen_random_uuid();
    other_pair uuid := gen_random_uuid();
    photo uuid := gen_random_uuid();
    answer_id uuid := gen_random_uuid();
    store uuid := gen_random_uuid();
BEGIN
    INSERT INTO user_account(user_id, phone_number_hash, phone_number_encrypted)
        SELECT id, id::text, ''::bytea FROM unnest(ARRAY[a,b,outsider]) id;
    INSERT INTO user_profile(user_id, firstname, birthdate)
        SELECT id, 'Fixture', DATE '1990-01-01' FROM unnest(ARRAY[a,b,outsider]) id;
    INSERT INTO match_init(id,user1_id,user2_id,continuation_initiator_id) VALUES (pair,a,b,a);
    INSERT INTO match_init(id,user1_id,user2_id) VALUES (other_pair,b,outsider);
    INSERT INTO match_state(match_id,user_id) VALUES (pair,a),(pair,b);
    INSERT INTO chat_message(match_id,sender_id,content) VALUES (pair,a,'fixture');
    INSERT INTO continuation_reservation(match_id,user_id,source,week_start)
        VALUES (pair,b,'free',DATE '2026-12-28');

    BEGIN
        UPDATE match_init SET user2_id=outsider WHERE id=pair;
        RAISE EXCEPTION 'replaced a participant';
    EXCEPTION WHEN check_violation THEN NULL;
    END;
    BEGIN
        UPDATE match_init SET continuation_initiator_id=outsider WHERE id=pair;
        RAISE EXCEPTION 'accepted an unrelated initiator';
    EXCEPTION WHEN check_violation THEN NULL;
    END;
    BEGIN
        INSERT INTO match_state(match_id,user_id) VALUES (pair,outsider);
        RAISE EXCEPTION 'accepted a third state';
    EXCEPTION WHEN check_violation THEN NULL;
    END;
    BEGIN
        INSERT INTO chat_message(match_id,sender_id,content) VALUES (pair,outsider,'fixture');
        RAISE EXCEPTION 'accepted an unrelated sender';
    EXCEPTION WHEN check_violation THEN NULL;
    END;
    BEGIN
        UPDATE chat_message SET sender_id=outsider WHERE match_id=pair;
        RAISE EXCEPTION 'reassigned a message';
    EXCEPTION WHEN check_violation THEN NULL;
    END;
    BEGIN
        UPDATE chat_message SET match_id=other_pair WHERE match_id=pair;
        RAISE EXCEPTION 'moved a message to another conversation without its sender';
    EXCEPTION WHEN check_violation THEN NULL;
    END;
    BEGIN
        UPDATE match_state SET match_id=other_pair WHERE match_id=pair AND user_id=a;
        RAISE EXCEPTION 'moved a state to an unrelated match';
    EXCEPTION WHEN check_violation THEN NULL;
    END;
    BEGIN
        INSERT INTO continuation_reservation(match_id,user_id,source,week_start)
            VALUES (pair,outsider,'free',DATE '2026-12-28');
        RAISE EXCEPTION 'accepted an unrelated reservation';
    EXCEPTION WHEN check_violation THEN NULL;
    END;
    BEGIN
        UPDATE continuation_reservation SET user_id=outsider WHERE match_id=pair;
        RAISE EXCEPTION 'reassigned a reservation';
    EXCEPTION WHEN check_violation THEN NULL;
    END;

    INSERT INTO user_photo(id,user_id,object_key,status)
        VALUES (photo,a,'profile-photos/' || a || '/' || photo || '.webp','pending');
    INSERT INTO user_profile_answer(id,user_id,question_id,answer,position)
        VALUES (answer_id,a,(SELECT id FROM profile_question LIMIT 1),'Fixture answer',1);
    INSERT INTO content_moderation_case(user_id,content_type,photo_id,bio_user_id,profile_answer_id,status,policy_version)
        VALUES (a,'photo',photo,NULL,NULL,'pending','test'),
               (a,'bio',NULL,a,NULL,'pending','test'),
               (a,'profile_answer',NULL,NULL,answer_id,'pending','test');
    INSERT INTO photo_upload_request(user_id,idempotency_key,request_sha256,photo_id,status)
        VALUES (a,gen_random_uuid(),sha256('fixture'),photo,'processing');
    BEGIN
        UPDATE content_moderation_case SET user_id=b WHERE bio_user_id=a;
        RAISE EXCEPTION 'accepted another bio owner';
    EXCEPTION WHEN check_violation THEN NULL;
    END;
    BEGIN
        UPDATE content_moderation_case SET user_id=b WHERE photo_id=photo;
        RAISE EXCEPTION 'accepted another photo owner';
    EXCEPTION WHEN foreign_key_violation THEN NULL;
    END;
    BEGIN
        UPDATE content_moderation_case SET user_id=b WHERE profile_answer_id=answer_id;
        RAISE EXCEPTION 'accepted another answer owner';
    EXCEPTION WHEN foreign_key_violation THEN NULL;
    END;
    BEGIN
        UPDATE photo_upload_request SET user_id=b WHERE photo_id=photo;
        RAISE EXCEPTION 'accepted another upload owner';
    EXCEPTION WHEN foreign_key_violation THEN NULL;
    END;
    DELETE FROM user_photo WHERE id=photo;
    IF EXISTS (SELECT FROM content_moderation_case WHERE photo_id=photo)
       OR NOT EXISTS (SELECT FROM photo_upload_request WHERE user_id=a AND photo_id IS NULL) THEN
        RAISE EXCEPTION 'photo deletion damaged its upload history';
    END IF;

    INSERT INTO billing_store_account(id,user_id,google_account_id)
        VALUES (store,a,encode(sha256(store::text::bytea),'hex'));
    INSERT INTO billing_store_subscription(user_id,account_id,provider,original_id,reference_encrypted,
        environment,product_id,transaction_id,billing_period,status,starts_at,expires_at,auto_renew,verified_at)
        VALUES (a,store,'app_store',store::text,'','sandbox','fixture','fixture','annual','active',
                now(),now()+interval '1 year',false,now());
    BEGIN
        UPDATE billing_store_subscription SET user_id=b WHERE account_id=store;
        RAISE EXCEPTION 'accepted a mismatched subscription';
    EXCEPTION WHEN foreign_key_violation THEN NULL;
    END;
    BEGIN
        UPDATE billing_store_account SET user_id=b WHERE id=store;
        RAISE EXCEPTION 'changed the account owner behind a subscription';
    EXCEPTION WHEN foreign_key_violation THEN NULL;
    END;
    INSERT INTO user_presence(user_id,latitude,longitude,is_location_fresh)
        VALUES (a,-90,-180,true),(b,90,180,false),(outsider,NULL,NULL,false);
    BEGIN
        UPDATE user_presence SET latitude=90.000001 WHERE user_id=a;
        RAISE EXCEPTION 'accepted an invalid latitude';
    EXCEPTION WHEN check_violation THEN NULL;
    END;
    BEGIN
        UPDATE user_presence SET longitude=-180.000001 WHERE user_id=b;
        RAISE EXCEPTION 'accepted an invalid longitude';
    EXCEPTION WHEN check_violation THEN NULL;
    END;
    BEGIN
        UPDATE user_presence SET longitude=NULL WHERE user_id=b;
        RAISE EXCEPTION 'accepted an incomplete location';
    EXCEPTION WHEN check_violation THEN NULL;
    END;
    BEGIN
        UPDATE user_presence SET is_location_fresh=true WHERE user_id=outsider;
        RAISE EXCEPTION 'accepted freshness without a location';
    EXCEPTION WHEN check_violation THEN NULL;
    END;

    PERFORM fct_anonymize_user(a);
    IF EXISTS (SELECT FROM match_state WHERE match_id=pair AND user_id=a)
       OR NOT EXISTS (SELECT FROM chat_message WHERE match_id=pair AND content='[Message supprimé]')
       OR NOT EXISTS (SELECT FROM billing_store_subscription WHERE account_id=store AND user_id IS NULL)
       OR EXISTS (SELECT FROM content_moderation_case WHERE user_id=a) THEN
        RAISE EXCEPTION 'erasure did not preserve the expected history';
    END IF;
END;
$$;
ROLLBACK;
