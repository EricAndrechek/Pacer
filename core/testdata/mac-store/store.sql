-- A store of the Mac app as 0.9 leaves it, with invented work in it. Make a file of it with
--   sqlite3 pacer.sqlite < store.sql
-- The tables are the ones the import reads, as Core Data writes them. Times are seconds since
-- 2001-01-01 UTC: 794577600 is 2026-03-07 12:00.
--
-- The app's preferences are a file beside it: `preferences.plist`, in the binary form that
-- macOS writes (made with `plutil -convert binary1`).

PRAGMA journal_mode = WAL;
BEGIN;

CREATE TABLE Z_METADATA (Z_VERSION INTEGER PRIMARY KEY, Z_UUID VARCHAR(255), Z_PLIST BLOB);
INSERT INTO Z_METADATA VALUES (1, '00000000-0000-4000-8000-00000000ACE1', NULL);

-- Requests.

CREATE TABLE ZTOKENSAMPLE ( Z_PK INTEGER PRIMARY KEY, Z_ENT INTEGER, Z_OPT INTEGER, ZCACHECREATION1HTOKENS INTEGER, ZCACHECREATION5MTOKENS INTEGER, ZCACHEREADTOKENS INTEGER, ZINPUTTOKENS INTEGER, ZOUTPUTTOKENS INTEGER, ZSAMPLEDAT TIMESTAMP, ZSOURCECOSTUSD FLOAT, ZCCVERSION VARCHAR, ZDATE VARCHAR, ZDEDUPKEY VARCHAR, ZMODEL VARCHAR, ZPROJECTPATH VARCHAR, ZSESSIONID VARCHAR , ZORIGINALPROJECTPATH VARCHAR, ZLOCALHOUR INTEGER, ZACCOUNTID VARCHAR, ZINFERENCEGEO VARCHAR, ZSPEED VARCHAR, ZTHINKINGTOKENS INTEGER);

INSERT INTO ZTOKENSAMPLE (Z_PK, Z_ENT, Z_OPT, ZDEDUPKEY, ZSAMPLEDAT, ZDATE, ZLOCALHOUR, ZSESSIONID, ZMODEL, ZORIGINALPROJECTPATH, ZPROJECTPATH, ZACCOUNTID, ZINPUTTOKENS, ZOUTPUTTOKENS, ZCACHEREADTOKENS, ZCACHECREATION5MTOKENS, ZCACHECREATION1HTOKENS, ZTHINKINGTOKENS, ZCCVERSION, ZSPEED, ZINFERENCEGEO, ZSOURCECOSTUSD) VALUES
  -- A session whose transcript is gone. A whole number of seconds is kept as one.
  (1, 24, 1, 'msg_01:req_01', 794404800, '2026-03-05', 12, 's-gone', 'claude-opus-4-5-20251101', '/work/acme/app/web', '/work/acme/app', 'acme', 100, 2000, 30000, 4000, 500, 700, '2.1.60', 'standard', 'us', 0.25),
  -- An answer of two model calls.
  (2, 24, 1, 'msg_02:req_02#0', 794404860.123, '2026-03-05', 12, 's-gone', 'claude-haiku-4-5-20251001', '/work/acme/app', '/work/acme/app', 'acme', 40, 10, 0, 0, 0, NULL, '2.1.60', NULL, NULL, NULL),
  (3, 24, 1, 'msg_02:req_02', 794404860.123, '2026-03-05', 12, 's-gone', 'claude-opus-4-5-20251101', '/work/acme/app', '/work/acme/app', 'acme', 50, 900, 10000, 3000, 0, NULL, '2.1.60', NULL, NULL, NULL),
  -- Two messages of one request.
  (4, 24, 1, 'msg_03:req_03', 794404920.5, '2026-03-05', 12, 's-gone', 'claude-opus-4-5-20251101', '/work/acme/app', '/work/acme/app', 'acme', 7, 70, 0, 0, 0, NULL, '2.1.60', NULL, NULL, NULL),
  (5, 24, 1, 'msg_04:req_03', 794404921.5, '2026-03-05', 12, 's-gone', 'claude-opus-4-5-20251101', '/work/acme/app', '/work/acme/app', 'acme', 8, 80, 0, 0, 0, NULL, '2.1.60', NULL, NULL, NULL),
  -- Without a key, and with one that is none.
  (6, 24, 1, NULL, 794491200.25, '2026-03-06', 12, 's-gone', 'claude-opus-4-5-20251101', '/work/acme/app', '/work/acme/app', 'acme', 10, 20, 0, 0, 0, NULL, '2.1.60', NULL, NULL, NULL),
  (7, 24, 1, 'gateway:msg_05:req_05', 794491210, '2026-03-06', 12, 's-gone', 'claude-opus-4-5-20251101', '/work/acme/app', '/work/acme/app', 'acme', 11, 21, 0, 0, 0, NULL, '2.1.60', NULL, NULL, NULL),
  -- A session whose transcript is still there: one without a key, one that the app knew from
  -- the middle of the answer, and one as it is.
  (8, 24, 1, NULL, 794491220.75, '2026-03-06', 12, 's-here', 'claude-opus-4-5-20251101', '/work/acme/app', '/work/acme/app', 'acme', 12, 22, 0, 0, 0, NULL, '2.1.60', NULL, NULL, NULL),
  (9, 24, 1, 'msg_10:req_10', 794491230, '2026-03-06', 12, 's-here', 'claude-opus-4-5-20251101', '/work/acme/app', '/work/acme/app', 'acme', 13, 3, 0, 0, 0, NULL, '2.1.60', NULL, NULL, NULL),
  (10, 24, 1, 'msg_11:req_11', 794491240, '2026-03-06', 12, 's-here', 'claude-opus-4-5-20251101', '/work/acme/app', '/work/acme/app', 'acme', 14, 24, 0, 0, 0, NULL, '2.1.60', NULL, NULL, NULL),
  -- Made up by Claude Code itself, and one that cannot be.
  (11, 24, 1, 'msg_12:req_12', 794491250, '2026-03-06', 12, 's-gone', '<synthetic>', '/work/acme/app', '/work/acme/app', 'acme', 0, 0, 0, 0, 0, NULL, '2.1.60', NULL, NULL, NULL),
  (12, 24, 1, 'msg_13:req_13', 794491260, '2026-03-06', 12, 's-gone', 'claude-opus-4-5-20251101', '/work/acme/app', '/work/acme/app', 'acme', -5, 25, 0, 0, 0, NULL, '2.1.60', NULL, NULL, NULL),
  -- While nobody was logged in, as far as the app knew.
  (13, 24, 1, 'msg_20:req_20', 794586600, '2026-03-07', 14, 's-gap', 'claude-opus-4-5-20251101', '/work/globex/site', '/work/globex/site', NULL, 1, 100, 0, 0, 0, NULL, '2.1.61', NULL, NULL, NULL),
  -- A session on another login than the rest, long after the last change of it; one that
  -- changed its login, and one of an agent of Claude Desktop's, in a folder of its virtual
  -- machine.
  (14, 24, 1, 'msg_21:req_21', 794595600, '2026-03-07', 17, 's-profile', 'claude-opus-4-5-20251101', '/work/globex/site', '/work/globex/site', 'globex', 2, 200, 0, 0, 0, NULL, '2.1.61', NULL, NULL, NULL),
  (15, 24, 1, 'msg_22:req_22', 794595660, '2026-03-07', 17, 's-profile', 'claude-opus-4-5-20251101', '/work/globex/site', '/work/globex/site', 'globex', 3, 300, 0, 0, 0, NULL, '2.1.61', NULL, NULL, NULL),
  (16, 24, 1, 'msg_23:req_23', 794590320, '2026-03-07', 15, 's-mixed', 'claude-opus-4-5-20251101', '/private/tmp/try', '/private/tmp/try', 'acme', 4, 400, 0, 0, 0, NULL, '2.1.61', NULL, NULL, NULL),
  (17, 24, 1, 'msg_24:req_24', 794590380, '2026-03-07', 15, 's-mixed', 'claude-opus-4-5-20251101', '/private/tmp/try', '/private/tmp/try', 'globex', 5, 500, 0, 0, 0, NULL, '2.1.61', NULL, NULL, NULL),
  (18, 24, 1, 'msg_25:req_25', 794590440, '2026-03-07', 15, 's-agent', 'claude-opus-4-5-20251101', '/sessions/brave-otter', 'Claude Desktop (agent)', 'acme', 6, 600, 0, 0, 0, NULL, '2.1.61', NULL, NULL, NULL);

-- What the app had added up, at the prices of its time: one request of the first day was
-- answered in the US, for a tenth more. Those of 2026-03-06 that are left out are in it.

CREATE TABLE ZDAILYAGGREGATE ( Z_PK INTEGER PRIMARY KEY, Z_ENT INTEGER, Z_OPT INTEGER, ZCACHECREATION1HTOKENS INTEGER, ZCACHECREATION5MTOKENS INTEGER, ZCACHEREADTOKENS INTEGER, ZINPUTTOKENS INTEGER, ZOUTPUTTOKENS INTEGER, ZTOTALCOSTUSD FLOAT, ZDATE VARCHAR, ZDATEMODELKEY VARCHAR, ZMODEL VARCHAR , ZCOSTINPUT FLOAT, ZCOSTCACHEREAD FLOAT, ZCOSTOUTPUT FLOAT, ZPRICEDBYRECORDIDS VARCHAR, ZCOSTCACHEWRITE5M FLOAT, ZCOSTCACHEWRITE1H FLOAT);

INSERT INTO ZDAILYAGGREGATE (Z_PK, Z_ENT, Z_OPT, ZDATE, ZMODEL, ZINPUTTOKENS, ZOUTPUTTOKENS, ZCACHEREADTOKENS, ZCACHECREATION5MTOKENS, ZCACHECREATION1HTOKENS, ZTOTALCOSTUSD) VALUES
  (1, 9, 1, '2026-03-05', 'claude-opus-4-5-20251101', 165, 3050, 40000, 7000, 500, 0.155375),
  (2, 9, 1, '2026-03-05', 'claude-haiku-4-5-20251001', 40, 10, 0, 0, 0, 0.00009),
  (3, 9, 1, '2026-03-06', 'claude-opus-4-5-20251101', 55, 115, 0, 0, 0, 0.00315),
  (4, 9, 1, '2026-03-07', 'claude-opus-4-5-20251101', 21, 2100, 0, 0, 0, 0.052605);

-- Limits. The app kept the windows and the server's list of limits apart, and moved both to
-- the archive for the accounts that were not logged in.

CREATE TABLE ZRATELIMITSAMPLE ( Z_PK INTEGER PRIMARY KEY, Z_ENT INTEGER, Z_OPT INTEGER, ZRESETSAT TIMESTAMP, ZSAMPLEDAT TIMESTAMP, ZUSEDPERCENTAGE FLOAT, ZSOURCE VARCHAR, ZWINDOW VARCHAR , ZACCOUNTID VARCHAR, ZLANEID VARCHAR);

INSERT INTO ZRATELIMITSAMPLE (Z_PK, Z_ENT, Z_OPT, ZSAMPLEDAT, ZACCOUNTID, ZSOURCE, ZWINDOW, ZUSEDPERCENTAGE, ZRESETSAT) VALUES
  (1, 20, 1, 794578200.5, 'globex', 'oauth', 'five_hour', 39, 794586600.456),
  (2, 20, 1, 794578200.5, 'globex', 'oauth', 'seven_day', 12, 795009600.456),
  -- Again in the same minute.
  (3, 20, 1, 794578230.5, 'globex', 'oauth', 'five_hour', 40, 794586600.457),
  -- From a switcher, for an account that was not logged in.
  (4, 20, 1, 794578300, 'acme', 'cswap', 'five_hour', 5, 794586600),
  (5, 20, 1, 794578300, 'acme', 'cswap', 'seven_day', 60, 795009600),
  -- From before the app had accounts, and for one it could not name.
  (6, 20, 1, 794491200, NULL, 'oauth', 'five_hour', 22, 794500200),
  (7, 20, 1, 794586600, 'default', 'oauth', 'five_hour', 1, 794600000),
  -- Without a share.
  (8, 20, 1, 794586660, 'acme', 'oauth', 'five_hour', NULL, NULL);

CREATE TABLE ZUSAGELIMITSAMPLE ( Z_PK INTEGER PRIMARY KEY, Z_ENT INTEGER, Z_OPT INTEGER, ZISACTIVE INTEGER, ZPERCENT FLOAT, ZRESETSAT TIMESTAMP, ZSAMPLEDAT TIMESTAMP, ZGROUP VARCHAR, ZIDENTITY VARCHAR, ZKIND VARCHAR, ZLABEL VARCHAR, ZMODELDISPLAYNAME VARCHAR, ZMODELID VARCHAR, ZSEVERITY VARCHAR, ZSOURCE VARCHAR, ZSURFACE VARCHAR , ZACCOUNTID VARCHAR, ZLANEID VARCHAR);

INSERT INTO ZUSAGELIMITSAMPLE (Z_PK, Z_ENT, Z_OPT, ZSAMPLEDAT, ZACCOUNTID, ZSOURCE, ZKIND, ZPERCENT, ZRESETSAT, ZMODELDISPLAYNAME, ZSEVERITY, ZISACTIVE) VALUES
  (1, 28, 1, 794578200.5, 'globex', 'oauth', 'session', 39, 794586600.456, NULL, 'warning', 1),
  (2, 28, 1, 794578200.5, 'globex', 'oauth', 'weekly_all', 12, 795009600.456, NULL, 'normal', 0),
  (3, 28, 1, 794578200.5, 'globex', 'oauth', 'weekly_scoped', 7, 795009600.456, 'Saga', 'normal', 0),
  (4, 28, 1, 794578300, 'acme', 'cswap', 'weekly_scoped', 33, 795009600, 'Saga', 'normal', 0);

CREATE TABLE ZEXTRAUSAGESAMPLE ( Z_PK INTEGER PRIMARY KEY, Z_ENT INTEGER, Z_OPT INTEGER, ZAMOUNTCENTS INTEGER, ZSAMPLEDAT TIMESTAMP, ZSOURCE VARCHAR , ZACCOUNTID VARCHAR);

INSERT INTO ZEXTRAUSAGESAMPLE VALUES (1, 13, 1, 250, 794578200.5, 'oauth', 'globex');

CREATE TABLE ZACCOUNTUSAGEARCHIVE ( Z_PK INTEGER PRIMARY KEY, Z_ENT INTEGER, Z_OPT INTEGER, ZAMOUNTCENTS INTEGER, ZRESETSAT TIMESTAMP, ZSAMPLEDAT TIMESTAMP, ZUSEDPERCENTAGE FLOAT, ZACCOUNTID VARCHAR, ZKIND VARCHAR, ZSOURCE VARCHAR, ZWINDOW VARCHAR , ZSEVERITY VARCHAR, ZSURFACE VARCHAR, ZLIMITKIND VARCHAR, ZLABEL VARCHAR, ZGROUP VARCHAR, ZMODELID VARCHAR, ZIDENTITY VARCHAR, ZMODELDISPLAYNAME VARCHAR, ZISACTIVE INTEGER, ZLANEID VARCHAR);

INSERT INTO ZACCOUNTUSAGEARCHIVE (Z_PK, Z_ENT, Z_OPT, ZKIND, ZSAMPLEDAT, ZACCOUNTID, ZSOURCE, ZWINDOW, ZLIMITKIND, ZUSEDPERCENTAGE, ZRESETSAT, ZSEVERITY, ZISACTIVE, ZAMOUNTCENTS) VALUES
  (1, 3, 1, 'rate_limit', 794404800, 'acme', 'oauth', 'five_hour', NULL, 100, 794412000, NULL, NULL, NULL),
  (2, 3, 1, 'rate_limit', 794404800, 'acme', 'oauth', 'seven_day', NULL, 30, 795009600, NULL, NULL, NULL),
  (3, 3, 1, 'usage_limit', 794404800, 'acme', 'oauth', NULL, 'session', 100, 794412000, 'critical', 1, NULL),
  (4, 3, 1, 'extra_usage', 794404800, 'acme', 'oauth', NULL, NULL, NULL, NULL, NULL, NULL, 1234),
  (5, 3, 1, 'rate_limit', 794404860, 'acme', 'oauth', 'five_hour', NULL, 100, 794412000, NULL, NULL, NULL);

-- Who was logged in. The first has been so since ever, the second was taken back, between the
-- third and the fourth nobody was, and the last is of a login of its own.

CREATE TABLE ZACCOUNTACTIVATION ( Z_PK INTEGER PRIMARY KEY, Z_ENT INTEGER, Z_OPT INTEGER, ZENDEDAT TIMESTAMP, ZSTARTEDAT TIMESTAMP, ZACCOUNTID VARCHAR, ZEVIDENCE VARCHAR, ZROOTPATH VARCHAR, ZSOURCE VARCHAR );

INSERT INTO ZACCOUNTACTIVATION (Z_PK, Z_ENT, Z_OPT, ZSTARTEDAT, ZENDEDAT, ZACCOUNTID, ZSOURCE, ZROOTPATH) VALUES
  (1, 2, 1, -63114076800, 794577600, 'acme', 'backfill', NULL),
  (2, 2, 1, 794578000, 794578000, 'acme', 'observed', NULL),
  (3, 2, 1, 794577600, 794584800, 'globex', 'observed', NULL),
  (4, 2, 1, 794588400, NULL, 'acme', 'credential', NULL),
  (5, 2, 1, 794577600, NULL, 'globex', 'observed', '/home/alex/.claude-globex');

CREATE TABLE ZACCOUNT ( Z_PK INTEGER PRIMARY KEY, Z_ENT INTEGER, Z_OPT INTEGER, ZISACTIVE INTEGER, ZLATESTEXTRAUSAGECENTS INTEGER, ZFIRSTSEENAT TIMESTAMP, ZLASTSEENAT TIMESTAMP, ZLATESTFIVEHOURPCT FLOAT, ZLATESTFIVEHOURRESETSAT TIMESTAMP, ZLATESTPOLLEDAT TIMESTAMP, ZLATESTSEVENDAYPCT FLOAT, ZLATESTSEVENDAYRESETSAT TIMESTAMP, ZDISPLAYNAME VARCHAR, ZID VARCHAR, ZORGANIZATIONID VARCHAR, ZSUBSCRIPTIONTYPE VARCHAR , ZEMAILADDRESS VARCHAR, ZORGANIZATIONNAME VARCHAR, ZSWITCHERSLOT INTEGER, ZRATELIMITTIER VARCHAR);

INSERT INTO ZACCOUNT (Z_PK, Z_ENT, Z_OPT, ZID, ZORGANIZATIONID, ZORGANIZATIONNAME, ZDISPLAYNAME, ZEMAILADDRESS, ZSUBSCRIPTIONTYPE, ZRATELIMITTIER) VALUES
  (1, 1, 1, 'acme', 'acme', 'Acme Corp', 'the big one', 'alex@acme.example', 'max', 'default_claude_max_5x'),
  (2, 1, 1, 'globex', 'globex', NULL, 'the other one', 'alex@globex.example', 'pro', NULL);

CREATE TABLE ZZ002ACCOUNTPLANEVENT ( Z_PK INTEGER PRIMARY KEY, Z_ENT INTEGER, Z_OPT INTEGER, ZOBSERVEDAT TIMESTAMP, ZACCOUNTID VARCHAR, ZKIND VARCHAR, ZPREVIOUSRATELIMITTIER VARCHAR, ZPREVIOUSSUBSCRIPTIONTYPE VARCHAR, ZRATELIMITTIER VARCHAR, ZREPORTEDBY VARCHAR, ZSUBSCRIPTIONTYPE VARCHAR );

INSERT INTO ZZ002ACCOUNTPLANEVENT (Z_PK, Z_ENT, Z_OPT, ZOBSERVEDAT, ZACCOUNTID, ZKIND, ZSUBSCRIPTIONTYPE, ZRATELIMITTIER) VALUES
  (1, 31, 1, 794491200, 'acme', 'first', 'max', 'default_claude_max_20x'),
  (2, 31, 1, 794592000, 'acme', 'changed', 'max', 'default_claude_max_5x');

-- What git said. Left out are the ones in no repository, without an address, and in a place
-- that is cleared.

CREATE TABLE ZPROJECTPATHPROBE ( Z_PK INTEGER PRIMARY KEY, Z_ENT INTEGER, Z_OPT INTEGER, ZPROBEDAT TIMESTAMP, ZGITROOT VARCHAR, ZPATH VARCHAR , ZORIGINURL VARCHAR, ZAUTOMERGEREJECTED INTEGER, ZORIGINBACKFILLATTEMPTED INTEGER);

INSERT INTO ZPROJECTPATHPROBE (Z_PK, Z_ENT, Z_OPT, ZPROBEDAT, ZPATH, ZGITROOT, ZORIGINURL) VALUES
  (1, 18, 1, 794404900.5, '/work/acme/app', '/work/acme/app', 'https://alex:not-a-secret@git.example.com/acme/app.git'),
  (2, 18, 1, 794404900.5, '/work/acme/app/web', '/work/acme/app', 'git@git.example.com:acme/app.git'),
  (3, 18, 1, 794590200, '/work/globex/site', NULL, NULL),
  (4, 18, 1, 794590200, '/work/globex/lib', '/work/globex/lib', NULL),
  (5, 18, 1, 794590320, '/private/tmp/try', '/private/tmp/try', 'https://git.example.com/acme/app.git');

-- What somebody set up. One folder was joined with another by hand, and one by the app, which
-- had found its repository.

CREATE TABLE ZPROJECTPATHALIAS ( Z_PK INTEGER PRIMARY KEY, Z_ENT INTEGER, Z_OPT INTEGER, ZCREATEDAT TIMESTAMP, ZCANONICALPATH VARCHAR, ZSOURCEPATH VARCHAR , ZISAUTOGENERATED INTEGER);

INSERT INTO ZPROJECTPATHALIAS (Z_PK, Z_ENT, Z_OPT, ZSOURCEPATH, ZCANONICALPATH, ZISAUTOGENERATED, ZCREATEDAT) VALUES
  (1, 17, 1, '/work/acme/app/web', '/work/acme/app', 1, 794404900.5),
  (2, 17, 1, '/work/globex/old-site', '/work/globex/site', 0, 794590300);

CREATE TABLE ZPROJECTMETA ( Z_PK INTEGER PRIMARY KEY, Z_ENT INTEGER, Z_OPT INTEGER, ZUPDATEDAT TIMESTAMP, ZCOLORHEX VARCHAR, ZPROJECTPATH VARCHAR , ZCOLORSEED VARCHAR);

INSERT INTO ZPROJECTMETA (Z_PK, Z_ENT, Z_OPT, ZPROJECTPATH, ZCOLORHEX, ZCOLORSEED, ZUPDATEDAT) VALUES
  (1, 16, 1, '/work/acme/app', '#2f80ed', 'app', 794590300),
  (2, 16, 1, '/work/globex/site', NULL, 'site', 794590300);

CREATE TABLE ZPROJECTBUDGET ( Z_PK INTEGER PRIMARY KEY, Z_ENT INTEGER, Z_OPT INTEGER, ZENABLED INTEGER, ZDAILYLIMITUSD FLOAT, ZUPDATEDAT TIMESTAMP, ZWEEKLYLIMITUSD FLOAT, ZPROJECTPATH VARCHAR );

INSERT INTO ZPROJECTBUDGET (Z_PK, Z_ENT, Z_OPT, ZPROJECTPATH, ZDAILYLIMITUSD, ZWEEKLYLIMITUSD, ZENABLED, ZUPDATEDAT) VALUES
  (1, 13, 1, '/work/acme/app', 20, 80.5, 1, 794590300),
  (2, 13, 1, '/work/globex/site', NULL, 50, 0, 794590300);

CREATE TABLE ZPROJECTCOLLECTION ( Z_PK INTEGER PRIMARY KEY, Z_ENT INTEGER, Z_OPT INTEGER, ZSORTORDER INTEGER, ZCREATEDAT TIMESTAMP, ZCOLORSEED VARCHAR, ZID VARCHAR, ZNAME VARCHAR, ZCHILDCOLLECTIONIDSJSON BLOB, ZEXCLUDEPATHSJSON BLOB, ZINCLUDEPATHSJSON BLOB, ZRULESJSON BLOB, ZCOLORHEX VARCHAR );

INSERT INTO ZPROJECTCOLLECTION (Z_PK, Z_ENT, Z_OPT, ZID, ZNAME, ZCOLORHEX, ZCOLORSEED, ZSORTORDER, ZCREATEDAT, ZINCLUDEPATHSJSON, ZCHILDCOLLECTIONIDSJSON, ZEXCLUDEPATHSJSON, ZRULESJSON) VALUES
  (1, 14, 1, 'c1', 'Clients', '#eb5757', 'Clients', 2, 794590300, CAST('["/work/acme/app"]' AS BLOB), CAST('["c2"]' AS BLOB), CAST('["/private/tmp/try"]' AS BLOB), CAST('["~/clients","/private/tmp"]' AS BLOB)),
  (2, 14, 1, 'c2', 'Globex', NULL, 'Globex', 1, 794590300, CAST('[]' AS BLOB), CAST('[]' AS BLOB), CAST('[]' AS BLOB), CAST('["**/globex/*","globex"]' AS BLOB));

-- Alerts. A limit has a row for each of its percentages.

CREATE TABLE ZALERTRULE ( Z_PK INTEGER PRIMARY KEY, Z_ENT INTEGER, Z_OPT INTEGER, ZENABLED INTEGER, ZCREATEDAT TIMESTAMP, ZTHRESHOLDVALUE FLOAT, ZID VARCHAR, ZMETRIC VARCHAR, ZNAME VARCHAR , ZSCOPEDWINDOW VARCHAR, ZACCOUNTID VARCHAR);

INSERT INTO ZALERTRULE (Z_PK, Z_ENT, Z_OPT, ZID, ZNAME, ZMETRIC, ZTHRESHOLDVALUE, ZENABLED, ZSCOPEDWINDOW, ZACCOUNTID, ZCREATEDAT) VALUES
  (1, 5, 1, 'r1', 'Busy day', 'today_cost', 100, 1, NULL, NULL, 794590300),
  (2, 5, 1, 'r2', 'Busy week', 'weekly_cost', 300.5, 0, NULL, 'acme', 794590300),
  (3, 5, 1, 'r3', '', 'today_tokens', 1000000, 1, NULL, NULL, 794590300),
  (4, 5, 1, 'r4', 'Saga 90%', 'rate_limit_pct', 90, 1, 'weekly_scoped|Saga|', NULL, 794590310),
  (5, 5, 1, 'r5', 'Saga 50%', 'rate_limit_pct', 50, 1, 'weekly_scoped|Saga|', NULL, 794590300),
  (6, 5, 1, 'r6', 'Saga 99%', 'rate_limit_pct', 99, 0, 'weekly_scoped|Saga|', NULL, 794590300),
  (7, 5, 1, 'r7', 'Saga 70%', 'rate_limit_pct', 70, 1, 'weekly_scoped|Saga|', 'globex', 794590300);

COMMIT;
