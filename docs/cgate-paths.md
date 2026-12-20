# C-Gate command index

Generated from the [packaged contracts](../toolkit-cli/src/cbus_toolkit/cgate-contract-inventory.json) by [build_cgate_index.py](build_cgate_index.py). Run `python3 docs/build_cgate_index.py --check` from the repository root to detect drift.

Look up the longest matching command path. **Physical** means some invocations use the bus. **Local** includes session state, database work and management operations. **Obsolete** returns 400. A local operation can still modify persistent state or interrupt service.

The LOGIN column applies when the optional programming gate is armed. **No** still requires applicable peer and ACCESS permissions. **Session** changes authentication. **Conditional** depends on arguments or lacks a single rule. Check [selector restrictions](cmqttd-cgate.md) and [session framing](integration.md) before use.

This table describes routing. It excludes some top-level names registered separately, including [CI, DEBUG, SAVE_TO_NVM, STORE and TEST_RESPONSE](cmqttd-cgate.md#extra-java-handlers-in-cmqttd). Use `CMQTT CAPABILITIES` on the connected daemon to check support for specific operations.

## Primary paths

434 paths include 232 physical, 200 local and 2 obsolete routes.

| Command path | Route | LOGIN |
| --- | --- | --- |
| `#` | Local | No |
| `//` | Local | No |
| `ACCESS ADD` | Local | Required |
| `ACCESS DELETE` | Local | Required |
| `ACCESS LIST` | Local | No |
| `ACCESS LOAD` | Local | Required |
| `ACCESS SAVE` | Local | Required |
| `ACCESS_CONTROL CLOSE` | Physical | Required |
| `ACCESS_CONTROL LOCK` | Physical | Required |
| `AIRCON` | Local | No |
| `AIRCON REFRESH` | Physical | No |
| `AIRCON SET_HUMIDITY_LOWER_GUARD_LIMIT` | Physical | Required |
| `AIRCON SET_HUMIDITY_SETBACK_LIMIT` | Physical | Required |
| `AIRCON SET_HUMIDITY_UPPER_GUARD_LIMIT` | Physical | Required |
| `AIRCON SET_HVAC_LOWER_GUARD_LIMIT` | Physical | Required |
| `AIRCON SET_HVAC_SETBACK_LIMIT` | Physical | Required |
| `AIRCON SET_HVAC_UPPER_GUARD_LIMIT` | Physical | Required |
| `AIRCON SET_WARD_OFF` | Physical | Required |
| `AIRCON SET_WARD_ON` | Physical | Required |
| `AIRCON SET_ZONE_HUMIDITY_MODE` | Physical | Required |
| `AIRCON SET_ZONE_HVAC_MODE` | Physical | Required |
| `APIVER` | Local | No |
| `APPLICATIONS GET_CATALOG` | Local | No |
| `AUDIO` | Local | No |
| `AUDIO CURRENT_FEED` | Physical | No |
| `AUDIO DYNAMIC_1` | Physical | Required |
| `AUDIO DYNAMIC_2` | Physical | Required |
| `AUDIO HIGH_PRIORITY` | Physical | Required |
| `AUDIO MUTE` | Physical | Required |
| `AUDIO NEXT_FEED` | Physical | Required |
| `AUDIO NEXT_LANGUAGE` | Physical | Required |
| `AUDIO OFF` | Physical | Required |
| `AUDIO ON` | Physical | Required |
| `AUDIO OUTPUT_COMMON_CONTROL` | Physical | Required |
| `AUDIO OUTPUT_DEVICE_STATUS_REQUEST` | Physical | No |
| `AUDIO OUTPUT_ERROR_CODE` | Physical | No |
| `AUDIO PREVIOUS_FEED` | Physical | Required |
| `AUDIO RAMP` | Physical | Required |
| `AUDIO REQUEST_CURRENT_FEED` | Physical | No |
| `AUDIO SET_FEED` | Physical | Required |
| `AUDIO TERMINATERAMP` | Physical | Required |
| `AUDIO ZONE_DESCRIPTOR_REQUEST` | Physical | No |
| `AUDIO ZONE_FEED_LABEL_REQUEST` | Physical | No |
| `BROADCAST_EVENT` | Local | Required |
| `CALCULATOR TEST` | Local | No |
| `CGL` | Local | No |
| `CGL EXPORT` | Local | No |
| `CGL IMPORT` | Local | Required |
| `CLOCK` | Local | No |
| `CLOCK DATE` | Physical | No |
| `CLOCK REQUEST_REFRESH` | Physical | No |
| `CLOCK TIME` | Physical | No |
| `CONFIG` | Local | No |
| `CONFIG GET` | Local | No |
| `CONFIG INFO` | Local | No |
| `CONFIG LOAD` | Local | Required |
| `CONFIG OBGET` | Local | No |
| `CONFIG OBRESET` | Local | Required |
| `CONFIG OBSET` | Local | Required |
| `CONFIG SAVE` | Local | Required |
| `CONFIG SET` | Local | Required |
| `CONFIRM` | Local | Required |
| `CONVERTUNIT CHECK` | Local | No |
| `CONVERTUNIT CONVERT` | Local | Required |
| `DALI ADDRESS_UNKNOWN` | Physical | Conditional |
| `DALI BROKEN` | Physical | No |
| `DALI CATALOG` | Local | No |
| `DALI CATALOG GET_SPEC` | Local | No |
| `DALI CATALOG LIST` | Local | No |
| `DALI CATALOG RELOAD` | Local | Required |
| `DALI CHECK_FOR_UNKNOWN` | Physical | No |
| `DALI COLOUR_POWER_FAIL_PARAMS` | Physical | No |
| `DALI COLOUR_TEMPERATURE` | Physical | No |
| `DALI COLOUR_TYPE` | Physical | No |
| `DALI COMMON_PARAMS` | Physical | No |
| `DALI COMMON_READ_ONLY_PARAMS` | Physical | No |
| `DALI CONFLICTING` | Physical | No |
| `DALI DISCOVER_GTIN_SERIAL` | Physical | No |
| `DALI DISCOVER_KNOWN_FULL_INFO` | Physical | No |
| `DALI DISCOVER_KNOWN_TYPE_INFO` | Physical | No |
| `DALI DISCOVER_STATUS_INFO` | Physical | No |
| `DALI EMERGENCY` | Local | No |
| `DALI EMERGENCY INHIBIT` | Physical | Conditional |
| `DALI EMERGENCY PARAMS` | Physical | No |
| `DALI EMERGENCY RELIGHT` | Physical | Conditional |
| `DALI EMERGENCY REST` | Physical | Conditional |
| `DALI EMERGENCY SET_LEVEL_MANY` | Physical | Conditional |
| `DALI EMERGENCY SET_PARAMS` | Physical | Conditional |
| `DALI EMERGENCY SET_PROLONG_MANY` | Physical | Conditional |
| `DALI EMERGENCY SET_TEST_TIMEOUT_MANY` | Physical | Conditional |
| `DALI EMERGENCY START_DURATION_TEST` | Physical | Conditional |
| `DALI EMERGENCY START_FUNCTION_TEST` | Physical | Conditional |
| `DALI EMERGENCY STATUS` | Physical | No |
| `DALI EMERGENCY STOP_TEST` | Physical | Conditional |
| `DALI EMERGENCY TEST_STATUS` | Physical | No |
| `DALI EMERGENCY UPDATE_TEST_STATUS` | Physical | Conditional |
| `DALI ERROR_REPORTING` | Local | No |
| `DALI ERROR_REPORTING ACK_ALL_ERRORS_ACTION_SELECTOR` | Physical | No |
| `DALI ERROR_REPORTING DEVICE_ID` | Physical | No |
| `DALI ERROR_REPORTING ENABLE_GROUP` | Physical | No |
| `DALI ERROR_REPORTING INTERVAL` | Physical | No |
| `DALI ERROR_REPORTING MODE` | Physical | No |
| `DALI ERROR_REPORTING NETWORK_PATH` | Physical | No |
| `DALI ERROR_REPORTING RESEND_ACTION_SELECTOR` | Physical | No |
| `DALI ERROR_REPORTING SET_ACK_ALL_ERRORS_ACTION_SELECTOR` | Physical | Required |
| `DALI ERROR_REPORTING SET_DEVICE_ID` | Physical | Required |
| `DALI ERROR_REPORTING SET_ENABLE_GROUP` | Physical | Required |
| `DALI ERROR_REPORTING SET_INTERVAL` | Physical | Required |
| `DALI ERROR_REPORTING SET_MODE` | Physical | Required |
| `DALI ERROR_REPORTING SET_NETWORK_PATH` | Physical | Required |
| `DALI ERROR_REPORTING SET_RESEND_ACTION_SELECTOR` | Physical | Required |
| `DALI ERROR_REPORTING SET_STORE_OPTION` | Physical | Required |
| `DALI ERROR_REPORTING SET_TRIGGER_REPORT_GROUP` | Physical | Required |
| `DALI ERROR_REPORTING SET_USED_DEVICE_MASK` | Physical | Required |
| `DALI ERROR_REPORTING STORE_OPTION` | Physical | No |
| `DALI ERROR_REPORTING TRIGGER_REPORT_GROUP` | Physical | No |
| `DALI ERROR_REPORTING USED_DEVICE_MASK` | Physical | No |
| `DALI FACTORY_RESET` | Physical | Conditional |
| `DALI GATEWAY` | Local | No |
| `DALI GATEWAY DEVICE_ID_LIST` | Local | No |
| `DALI GATEWAY FACTORY_RESET` | Physical | Conditional |
| `DALI GATEWAY LIST` | Local | No |
| `DALI GATEWAY LOAD_PRESET` | Physical | Conditional |
| `DALI GATEWAY NAC_SUMMARY_LIST` | Local | No |
| `DALI GATEWAY PAGED_RECALL` | Physical | No |
| `DALI GATEWAY PAGED_STORE` | Physical | Required |
| `DALI GATEWAY PRIMARY_ADDRESS` | Physical | No |
| `DALI GATEWAY PROJECT_CUSTOM` | Local | No |
| `DALI GATEWAY READ_EXTENDED_PARAMETERS` | Physical | No |
| `DALI GATEWAY RESTART` | Physical | Conditional |
| `DALI GATEWAY SAVE_TO_NVM` | Physical | Conditional |
| `DALI GATEWAY SET_EXTENDED_PARAMETERS` | Local | Required |
| `DALI GATEWAY SET_PRIMARY_ADDRESS` | Physical | Required |
| `DALI GATEWAY SET_VIRTUAL_GROUP` | Physical | Required |
| `DALI GATEWAY SHORT_MAP` | Physical | No |
| `DALI GATEWAY VIRTUAL_GROUP` | Physical | No |
| `DALI GATEWAY WRITE_EXTENDED_PARAMETERS` | Physical | Required |
| `DALI GTIN` | Physical | No |
| `DALI KNOWN` | Physical | No |
| `DALI KNOWN_TYPE_INFO` | Physical | No |
| `DALI LED_PARAMS` | Physical | No |
| `DALI MEASUREMENT` | Local | No |
| `DALI MEASUREMENT CLEAR_TRIGGER_GROUP` | Physical | No |
| `DALI MEASUREMENT LAMP_RUNNING_TIME` | Physical | No |
| `DALI MEASUREMENT REQUEST_TRIGGER_GROUP` | Physical | No |
| `DALI MEASUREMENT SET_CLEAR_TRIGGER_GROUP` | Physical | Required |
| `DALI MEASUREMENT SET_LAMP_RUNNING_TIME` | Physical | Required |
| `DALI MEASUREMENT SET_REQUEST_TRIGGER_GROUP` | Physical | Required |
| `DALI MISSING` | Physical | No |
| `DALI REASSIGN_ONE` | Physical | Conditional |
| `DALI RECALL_MAX` | Physical | Conditional |
| `DALI RECALL_MAX_MANY` | Physical | Conditional |
| `DALI RECALL_MIN` | Physical | Conditional |
| `DALI RECALL_OFF` | Physical | Conditional |
| `DALI RECALL_OFF_MANY` | Physical | Conditional |
| `DALI REMOVE_GROUP_MANY` | Physical | Conditional |
| `DALI REMOVE_MANY` | Physical | Conditional |
| `DALI REPLACE_BAD` | Physical | Conditional |
| `DALI RESCAN` | Physical | No |
| `DALI SCENE_VALUES_HIGH` | Physical | No |
| `DALI SCENE_VALUES_LOW` | Physical | No |
| `DALI SERIAL` | Physical | No |
| `DALI SESSION` | Local | No |
| `DALI SESSION CATALOG_DEVICE_ADD` | Local | Required |
| `DALI SESSION CATALOG_DEVICE_REMOVE` | Local | Required |
| `DALI SESSION DEPLOY` | Physical | Required |
| `DALI SESSION END` | Local | Required |
| `DALI SESSION EXTRACT` | Physical | Required |
| `DALI SESSION GET` | Local | No |
| `DALI SESSION LIST` | Local | No |
| `DALI SESSION LOAD` | Local | Required |
| `DALI SESSION MULTIGET` | Local | No |
| `DALI SESSION NEW` | Local | Required |
| `DALI SESSION SAVE` | Local | Required |
| `DALI SESSION SET` | Local | Required |
| `DALI SESSION SET_EXT_PARAMS` | Local | Required |
| `DALI SET_COLOUR_POWER_FAIL_PARAMS` | Physical | Conditional |
| `DALI SET_COLOUR_TEMPERATURE` | Physical | Conditional |
| `DALI SET_COMMON_PARAMS` | Physical | Conditional |
| `DALI SET_FAILURE_MANY` | Physical | Conditional |
| `DALI SET_GROUP_MANY` | Physical | Conditional |
| `DALI SET_LED_PARAMS` | Physical | Conditional |
| `DALI SET_MAX_MANY` | Physical | Conditional |
| `DALI SET_MIN_MANY` | Physical | Conditional |
| `DALI SET_RECOVERY_MANY` | Physical | Conditional |
| `DALI SET_SCENE_LEVEL_MANY` | Physical | Conditional |
| `DALI SET_SCENE_VALUES_HIGH` | Physical | Conditional |
| `DALI SET_SCENE_VALUES_LOW` | Physical | Conditional |
| `DALI SWAP_TWO` | Physical | Conditional |
| `DALI TRIGGER_SCENE` | Physical | Conditional |
| `DALI WINK_ECG_OFF` | Physical | Conditional |
| `DALI WINK_ECG_ON` | Physical | Conditional |
| `DBADD` | Local | Required |
| `DBADDSAFE` | Local | Required |
| `DBCOPY` | Local | Required |
| `DBCOPYSAFE` | Local | Required |
| `DBCREATE` | Physical | Required |
| `DBCREATENET` | Local | Required |
| `DBDELETE` | Local | Required |
| `DBGET` | Local | No |
| `DBGETJSON` | Local | No |
| `DBGETJSON NAC_OBJECTS_LIST` | Local | No |
| `DBGETJSON NAC_ROUTING_TABLE` | Local | No |
| `DBGETJSON NAC_TAGMAP` | Local | No |
| `DBGETXML` | Local | No |
| `DBLOAD` | Local | Required |
| `DBNETWORKPATH` | Local | No |
| `DBNEW` | Local | Required |
| `DBRENAMENET` | Local | Required |
| `DBRENAMENETSAFE` | Local | Required |
| `DBSAVE` | Local | Required |
| `DBSET` | Local | Required |
| `DBSETSAFE` | Local | Required |
| `DBSETXML` | Local | Required |
| `DBTAGLIST` | Local | No |
| `DBUPDATE` | Physical | Required |
| `DBVALIDATE` | Local | No |
| `DBVERIFY` | Physical | No |
| `DEPLOY_QUEUE ADD` | Physical | Required |
| `DEPLOY_QUEUE DELETE` | Local | Required |
| `DEPLOY_QUEUE DELETE_ALL` | Local | Required |
| `DEPLOY_QUEUE LIST` | Local | No |
| `DEPLOY_QUEUE RETRY` | Physical | Required |
| `DO` | Physical | Conditional |
| `ENABLE` | Local | No |
| `ENABLE LABEL` | Physical | No |
| `ENABLE REMOVE` | Local | No |
| `ENABLE SET` | Physical | No |
| `EREPORT` | Local | No |
| `EREPORT MESSAGE` | Physical | Required |
| `EVENT` | Local | No |
| `EVENT_CHANNEL LIST` | Local | No |
| `EVENT_CHANNEL SUB` | Local | Required |
| `EVENT_CHANNEL UNSUB` | Local | Required |
| `FILE DELETE` | Local | Required |
| `FILE DIR` | Local | No |
| `FILE DOWNLOAD` | Local | No |
| `FILE LS` | Local | No |
| `FILE MKDIR` | Local | Required |
| `FILE SHA256` | Local | No |
| `FILE UPLOAD` | Local | Required |
| `GET` | Local | No |
| `GETSTATE` | Local | No |
| `HELP` | Local | No |
| `ID` | Physical | No |
| `IDENTIFY OFF` | Physical | Required |
| `IDENTIFY ON` | Physical | Required |
| `IDENTIFY RAMP` | Physical | Required |
| `IDENTIFY TERMINATERAMP` | Physical | Required |
| `LABEL CLEAR` | Physical | Required |
| `LABEL CLEAREDLT` | Physical | Required |
| `LABEL KFIGET` | Physical | Required |
| `LABEL KFISET` | Physical | Required |
| `LIGHTING` | Local | No |
| `LIGHTING LABEL` | Physical | No |
| `LIGHTING OFF` | Physical | No |
| `LIGHTING ON` | Physical | No |
| `LIGHTING RAMP` | Physical | No |
| `LIGHTING TERMINATERAMP` | Physical | No |
| `LIGHTING UNICODELABEL` | Physical | No |
| `LOCK` | Local | Required |
| `LOG EXTRACT` | Local | Required |
| `LOGIN` | Local | Session |
| `LOGOUT` | Local | Session |
| `MEASUREMENT` | Local | No |
| `MEASUREMENT DATA` | Physical | Required |
| `MEDIATRANSPORT` | Local | No |
| `MEDIATRANSPORT CATEGORY_NAME` | Physical | Required |
| `MEDIATRANSPORT ENUMERATE` | Physical | No |
| `MEDIATRANSPORT ENUMERATION_SIZE` | Physical | Required |
| `MEDIATRANSPORT FORWARD` | Physical | Required |
| `MEDIATRANSPORT NEXT_CATEGORY` | Physical | Required |
| `MEDIATRANSPORT NEXT_SELECTION` | Physical | Required |
| `MEDIATRANSPORT NEXT_TRACK` | Physical | Required |
| `MEDIATRANSPORT PAUSE` | Physical | Required |
| `MEDIATRANSPORT PLAY` | Physical | Required |
| `MEDIATRANSPORT REPEAT` | Physical | Required |
| `MEDIATRANSPORT REWIND` | Physical | Required |
| `MEDIATRANSPORT SELECTION_NAME` | Physical | Required |
| `MEDIATRANSPORT SET_CATEGORY` | Physical | Required |
| `MEDIATRANSPORT SET_SELECTION` | Physical | Required |
| `MEDIATRANSPORT SET_TRACK` | Physical | Required |
| `MEDIATRANSPORT SHUFFLE` | Physical | Required |
| `MEDIATRANSPORT SOURCE_POWER` | Physical | Required |
| `MEDIATRANSPORT STATUS_REQUEST` | Physical | No |
| `MEDIATRANSPORT STOP` | Physical | Required |
| `MEDIATRANSPORT TOTAL_TRACKS` | Physical | Required |
| `MEDIATRANSPORT TRACK_NAME` | Physical | Required |
| `NET` | Local | No |
| `NET CHECKUNIT` | Physical | No |
| `NET CHECK_UNRAVEL` | Obsolete | No |
| `NET CLOCKS` | Physical | No |
| `NET CLOSE` | Local | Required |
| `NET CREATE` | Local | Required |
| `NET DELETE` | Local | Required |
| `NET FLUSH` | Local | Required |
| `NET LEARN` | Physical | Required |
| `NET LIST` | Local | No |
| `NET LIST_ALL` | Local | No |
| `NET LOAD` | Local | Required |
| `NET OPEN` | Local | Required |
| `NET PINGU` | Physical | No |
| `NET PROJECT_IDENTIFY` | Physical | No |
| `NET RENAME` | Local | Required |
| `NET SAVE` | Local | Required |
| `NET SET_PROJECT_IDENTIFY` | Physical | Required |
| `NET STATE_INTERVAL` | Obsolete | No |
| `NET SYNC` | Physical | No |
| `NET SYNCNEW` | Physical | No |
| `NET UNRAVEL` | Physical | Required |
| `NET UNRAVELUNIT` | Physical | Required |
| `NETWORK` | Local | No |
| `NETWORK LOCATE` | Physical | Required |
| `NEW` | Local | Required |
| `NOOP` | Local | No |
| `OFF` | Physical | No |
| `OID` | Local | No |
| `ON` | Physical | No |
| `PORT` | Local | No |
| `PORT CNISCAN` | Physical | Required |
| `PORT CNISCAN2` | Physical | Required |
| `PORT IFLIST` | Local | No |
| `PORT LIST` | Local | No |
| `PORT PROBE` | Physical | Required |
| `PORT REFRESH` | Local | Required |
| `PP CANCEL_LOCK` | Local | Required |
| `PP CATALOG_INFO` | Local | No |
| `PP COPY` | Local | Required |
| `PP DEBUG` | Local | No |
| `PP END` | Local | Required |
| `PP GET` | Local | No |
| `PP GET_RAW_DATA` | Local | No |
| `PP GET_UNIT_CATALOG` | Local | No |
| `PP GET_UNIT_SPEC` | Local | No |
| `PP INFO` | Local | No |
| `PP LIST_CATALOG_NUMBERS` | Local | No |
| `PP LIST_LOCK` | Local | No |
| `PP LOAD` | Physical | Required |
| `PP LOAD_FROM_FILE` | Local | Required |
| `PP LOCK` | Local | Required |
| `PP NEW` | Local | Required |
| `PP PATCH_VERSION` | Local | No |
| `PP QUICKGET` | Local | No |
| `PP RELOAD_CATALOG` | Local | Required |
| `PP RESET_TO_DEFAULTS` | Local | Required |
| `PP SAVE` | Physical | Required |
| `PP SAVE_TO_SOURCE` | Physical | Required |
| `PP SET` | Local | Required |
| `PP SET_RAW_DATA` | Local | Required |
| `PP START` | Local | Required |
| `PP UNITS` | Local | No |
| `PP UNLOCK` | Local | Required |
| `PP WRITE_PATCH` | Physical | Required |
| `PROGRAMMER ADD_INSTRUCTION` | Local | Required |
| `PROGRAMMER CANCEL_INSTRUCTION` | Local | Required |
| `PROGRAMMER CREATE` | Local | Required |
| `PROGRAMMER DELETE` | Local | Required |
| `PROGRAMMER LIST` | Local | No |
| `PROGRAMMER STATUS` | Local | No |
| `PROGRAMMER TEST` | Local | Required |
| `PROGRAMMER TRIGGER` | Physical | Required |
| `PROJECT` | Local | No |
| `PROJECT ARCHIVE` | Local | Required |
| `PROJECT CLOSE` | Local | Required |
| `PROJECT COPY` | Local | Required |
| `PROJECT DELETE` | Local | Required |
| `PROJECT DIR` | Local | No |
| `PROJECT DIRFULL` | Local | No |
| `PROJECT LIST` | Local | No |
| `PROJECT LOAD` | Local | Required |
| `PROJECT NEW` | Local | Required |
| `PROJECT RENAME` | Local | Required |
| `PROJECT REPAIR` | Local | Required |
| `PROJECT RESTORE` | Local | Required |
| `PROJECT SAVE` | Local | Required |
| `PROJECT START` | Local | Required |
| `PROJECT STOP` | Local | Required |
| `PROJECT USE` | Local | No |
| `QUIT` | Local | No |
| `RAMP` | Physical | No |
| `REPORT` | Local | No |
| `REPOSITORY LIST` | Local | No |
| `REPOSITORY USE` | Local | Required |
| `RUN` | Physical | Required |
| `SCENE` | Physical | Conditional |
| `SECURITY` | Local | No |
| `SECURITY ARM` | Physical | Required |
| `SECURITY DISPLAY_MESSAGE` | Physical | Required |
| `SECURITY EMULATE_KEYPAD` | Physical | Required |
| `SECURITY RAISE_ALARM` | Physical | Required |
| `SECURITY REQUEST_ZONE_NAME` | Physical | No |
| `SECURITY STATUS_REQUEST` | Physical | No |
| `SECURITY TAMPER` | Physical | Required |
| `SEND` | Physical | No |
| `SESSION_ID` | Local | No |
| `SESSION_ID ALL` | Local | No |
| `SESSION_ID TAG` | Local | No |
| `SET` | Physical | Required |
| `SHORTMESSAGE` | Local | No |
| `SHORTMESSAGE REFRESH` | Physical | No |
| `SHORTMESSAGE SEND` | Physical | Required |
| `SHOW` | Local | No |
| `SHUTDOWN` | Local | Required |
| `START_BACKGROUND_JOB` | Local | No |
| `STOP` | Local | Required |
| `TELEPHONY` | Local | No |
| `TELEPHONY CLEAR_DIVERSION` | Physical | Required |
| `TELEPHONY DIVERT` | Physical | Required |
| `TELEPHONY ISOLATE_SECONDARY_OUTLET` | Physical | Required |
| `TELEPHONY RECALL_LAST_NUMBER_REQUEST` | Physical | No |
| `TELEPHONY REJECT_INCOMING_CALL` | Physical | Required |
| `TEMPERATURE` | Local | No |
| `TEMPERATURE BROADCAST` | Physical | No |
| `TERMINATERAMP` | Physical | No |
| `TEST_SPAM` | Local | Required |
| `TEST_SPAM EREPORT` | Physical | Required |
| `TEST_SPAM LIGHTING` | Physical | Required |
| `TEST_SPAM LIST` | Local | Required |
| `TEST_SPAM STOP` | Local | Required |
| `TOPOLOGY` | Local | No |
| `TOPOLOGY EXPLORE` | Physical | No |
| `TRANSFORM MIGRATE_SQL` | Local | No |
| `TRANSFORM PROJECT` | Local | No |
| `TRANSFORM SQL_TO_XML` | Local | No |
| `TRANSFORM SQL_TO_XML_CGATE2` | Local | No |
| `TRANSFORM XML_TO_SQL` | Local | No |
| `TREE` | Local | No |
| `TREEXML` | Local | No |
| `TREEXMLDETAIL` | Local | No |
| `TRIGGER` | Local | No |
| `TRIGGER EVENT` | Physical | No |
| `TRIGGER LABEL` | Physical | No |
| `TRIGGER UNICODELABEL` | Physical | No |
| `UNLOCK` | Local | Required |

## Supplement paths

11 paths include 4 physical, 7 local and 0 obsolete routes.

| Command path | Route | LOGIN |
| --- | --- | --- |
| `APPLICATIONS` | Local | No |
| `CALCULATOR` | Local | No |
| `CMQTT CAPABILITIES` | Local | No |
| `CMQTT LABELS` | Local | No |
| `IDENTIFY` | Local | No |
| `LIGHTING STOP` | Physical | No |
| `REPOSITORY` | Local | No |
| `TRANSFORM` | Local | No |
| `TRIGGER INDICATORKILL` | Physical | No |
| `UNIT IDENTIFY` | Physical | No |
| `UNIT READMEM` | Physical | No |
