-- Existing NULLs have no reliable provenance. Only a new profile may start unlocked.
ALTER TABLE public.user_profile ADD COLUMN sex_locked boolean NOT NULL DEFAULT true;
ALTER TABLE public.user_profile ALTER COLUMN sex_locked SET DEFAULT false;
ALTER TABLE public.user_profile ADD COLUMN identity_revision uuid NOT NULL DEFAULT gen_random_uuid();

CREATE FUNCTION public.fct_keep_sex_lock() RETURNS trigger
LANGUAGE plpgsql SET search_path = pg_catalog AS $$
BEGIN
    IF TG_OP = 'UPDATE' THEN
        NEW.sex_locked := OLD.sex_locked OR NEW.sex_locked;
    END IF;
    NEW.sex_locked := NEW.sex_locked OR NEW.sex IS NOT NULL;
    IF TG_OP = 'UPDATE' THEN
        IF (OLD.firstname, OLD.birthdate, OLD.sex, OLD.sex_locked) IS DISTINCT FROM
           (NEW.firstname, NEW.birthdate, NEW.sex, NEW.sex_locked) THEN
            NEW.identity_revision := gen_random_uuid();
        ELSE
            NEW.identity_revision := OLD.identity_revision;
        END IF;
    END IF;
    RETURN NEW;
END;
$$;
REVOKE ALL ON FUNCTION public.fct_keep_sex_lock() FROM PUBLIC;
CREATE TRIGGER trg_keep_sex_lock BEFORE INSERT OR UPDATE OF firstname, birthdate, sex, sex_locked, identity_revision
ON public.user_profile FOR EACH ROW EXECUTE FUNCTION public.fct_keep_sex_lock();
