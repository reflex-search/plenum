//! The functions of `ClickHouse` 25.8 that a statement may call.
//!
//! `clickhouse_every_way_to_reach_a_function_is_checked` in `tests/live_read_only.rs` compares
//! these lists with a server and names each function that nobody has reviewed yet.

/// Each reads only its arguments and the server. `exists`, `grouping` and the `date_add` forms are
/// known to the parser alone.
pub(super) const FUNCTIONS: &str = "\
    _CAST abs accurateCast accurateCastOrDefault accurateCastOrNull acos acosh addDate addDays \
    addHours addInterval addMicroseconds addMilliseconds addMinutes addMonths addNanoseconds \
    addQuarters addressToLine addressToLineWithInlines addressToSymbol addSeconds \
    addTupleOfIntervals addWeeks addYears aes_decrypt_mysql aes_encrypt_mysql age alphaTokens and \
    appendTrailingCharIfAbsent array arrayAll arrayAUC arrayAUCPR arrayAvg arrayCompact \
    arrayConcat arrayCount arrayCumSum arrayCumSumNonNegative arrayDifference arrayDistinct \
    arrayDotProduct arrayElement arrayElementOrNull arrayEnumerate arrayEnumerateDense \
    arrayEnumerateDenseRanked arrayEnumerateUniq arrayEnumerateUniqRanked arrayExists arrayFill \
    arrayFilter arrayFirst arrayFirstIndex arrayFirstOrNull arrayFlatten arrayFold arrayIntersect \
    arrayJaccardIndex arrayJoin arrayLast arrayLastIndex arrayLastOrNull arrayLevenshteinDistance \
    arrayLevenshteinDistanceWeighted arrayMap arrayMax arrayMin arrayNormalizedGini \
    arrayPartialReverseSort arrayPartialShuffle arrayPartialSort arrayPopBack arrayPopFront \
    arrayPRAUC arrayProduct arrayPushBack arrayPushFront arrayRandomSample arrayResize \
    arrayReverse arrayReverseFill arrayReverseSort arrayReverseSplit arrayROCAUC arrayRotateLeft \
    arrayRotateRight arrayShiftLeft arrayShiftRight arrayShingles arrayShuffle arraySimilarity \
    arraySlice arraySort arraySplit arrayStringConcat arraySum arraySymmetricDifference arrayUnion \
    arrayUniq arrayWithConstant arrayZip arrayZipUnaligned ascii asin asinh assumeNotNull atan \
    atan2 atanh bar base32Decode base32Encode base58Decode base58Encode base64Decode base64Encode \
    base64URLDecode base64URLEncode basename bech32Decode bech32Encode bin bitAnd bitCount \
    bitHammingDistance bitmapAnd bitmapAndCardinality bitmapAndnot bitmapAndnotCardinality \
    bitmapBuild bitmapCardinality bitmapContains bitmapHasAll bitmapHasAny bitmapMax bitmapMin \
    bitmapOr bitmapOrCardinality bitmapSubsetInRange bitmapSubsetLimit bitmapToArray \
    bitmapTransform bitmapXor bitmapXorCardinality bitmaskToArray bitmaskToList bitNot bitOr \
    bitPositionsToArray bitRotateLeft bitRotateRight bitShiftLeft bitShiftRight bitSlice bitTest \
    bitTestAll bitTestAny bitXor BLAKE3 blockNumber blockSerializedSize blockSize buildId \
    byteHammingDistance byteSize byteSlice byteSwap caseWithExpr caseWithExpression \
    caseWithoutExpr caseWithoutExpression CAST cbrt ceil ceiling changeDay changeHour changeMinute \
    changeMonth changeSecond changeYear char CHAR_LENGTH CHARACTER_LENGTH cityHash64 clamp \
    coalesce colorOKLCHToSRGB colorSRGBToOKLCH compareSubstrings concat concat_ws \
    concatAssumeInjective concatWithSeparator concatWithSeparatorAssumeInjective connection_id \
    connectionId convertCharset cos cosh cosineDistance countDigits countEqual countMatches \
    countMatchesCaseInsensitive countSubstrings countSubstringsCaseInsensitive \
    countSubstringsCaseInsensitiveUTF8 CRC32 CRC32IEEE CRC64 curdate current_database current_date \
    current_query_id current_schemas current_timestamp current_user currentDatabase \
    currentProfiles currentQueryID currentRoles currentSchemas currentUser cutFragment cutIPv6 \
    cutQueryString cutQueryStringAndFragment cutToFirstSignificantSubdomain \
    cutToFirstSignificantSubdomainCustom cutToFirstSignificantSubdomainCustomRFC \
    cutToFirstSignificantSubdomainCustomWithWWW cutToFirstSignificantSubdomainCustomWithWWWRFC \
    cutToFirstSignificantSubdomainRFC cutToFirstSignificantSubdomainWithWWW \
    cutToFirstSignificantSubdomainWithWWWRFC cutURLParameter cutWWW damerauLevenshteinDistance \
    DATABASE DATE date_add date_bin DATE_DIFF DATE_FORMAT date_sub DATE_TRUNC dateAdd dateDiff \
    dateName dateSub dateTime64ToSnowflake dateTime64ToSnowflakeID dateTimeToSnowflake \
    dateTimeToSnowflakeID dateTimeToUUIDv7 dateTrunc DAY DAYOFMONTH DAYOFWEEK DAYOFYEAR \
    decodeHTMLComponent decodeURLComponent decodeURLFormComponent decodeXMLComponent decrypt \
    defaultProfiles defaultRoles defaultValueOfArgumentType defaultValueOfTypeName degrees \
    demangle detectCharset detectLanguage detectLanguageMixed detectLanguageUnknown \
    detectProgrammingLanguage detectTonality dictGet dictGetAll dictGetChildren dictGetDate \
    dictGetDateOrDefault dictGetDateTime dictGetDateTimeOrDefault dictGetDescendants \
    dictGetFloat32 dictGetFloat32OrDefault dictGetFloat64 dictGetFloat64OrDefault dictGetHierarchy \
    dictGetInt16 dictGetInt16OrDefault dictGetInt32 dictGetInt32OrDefault dictGetInt64 \
    dictGetInt64OrDefault dictGetInt8 dictGetInt8OrDefault dictGetIPv4 dictGetIPv4OrDefault \
    dictGetIPv6 dictGetIPv6OrDefault dictGetOrDefault dictGetOrNull dictGetString \
    dictGetStringOrDefault dictGetUInt16 dictGetUInt16OrDefault dictGetUInt32 \
    dictGetUInt32OrDefault dictGetUInt64 dictGetUInt64OrDefault dictGetUInt8 dictGetUInt8OrDefault \
    dictGetUUID dictGetUUIDOrDefault dictHas dictIsIn displayName distanceL1 distanceL2 \
    distanceL2Squared distanceLinf distanceLp divide divideDecimal divideOrNull domain domainRFC \
    domainWithoutWWW domainWithoutWWWRFC dotProduct dumpColumnStructure dynamicElement dynamicType \
    e editDistance editDistanceUTF8 empty emptyArrayDate emptyArrayDateTime emptyArrayFloat32 \
    emptyArrayFloat64 emptyArrayInt16 emptyArrayInt32 emptyArrayInt64 emptyArrayInt8 \
    emptyArrayString emptyArrayToSingle emptyArrayUInt16 emptyArrayUInt32 emptyArrayUInt64 \
    emptyArrayUInt8 enabledProfiles enabledRoles encodeURLComponent encodeURLFormComponent \
    encodeXMLComponent encrypt endsWith endsWithUTF8 equals erf erfc errorCodeToName evalMLMethod \
    exists exp exp10 exp2 extract extractAll extractAllGroups extractAllGroupsHorizontal \
    extractAllGroupsVertical extractGroups extractKeyValuePairs extractKeyValuePairsWithEscaping \
    extractTextFromHTML extractURLParameter extractURLParameterNames extractURLParameters \
    factorial farmFingerprint64 farmHash64 filesystemAvailable filesystemCapacity \
    filesystemUnreserved finalizeAggregation financialInternalRateOfReturn \
    financialInternalRateOfReturnExtended financialNetPresentValue \
    financialNetPresentValueExtended firstLine firstNonDefault firstSignificantSubdomain \
    firstSignificantSubdomainCustom firstSignificantSubdomainCustomRFC \
    firstSignificantSubdomainRFC flatten flattenTuple floor FORMAT_BYTES formatDateTime \
    formatDateTimeInJodaSyntax formatQuery formatQueryOrNull formatQuerySingleLine \
    formatQuerySingleLineOrNull formatReadableDecimalSize formatReadableQuantity \
    formatReadableSize formatReadableTimeDelta formatRow formatRowNoNewline FQDN fragment \
    FROM_BASE64 FROM_DAYS FROM_UNIXTIME from_utc_timestamp fromDaysSinceYearZero \
    fromDaysSinceYearZero32 fromModifiedJulianDay fromModifiedJulianDayOrNull fromUnixTimestamp \
    fromUnixTimestamp64Micro fromUnixTimestamp64Milli fromUnixTimestamp64Nano \
    fromUnixTimestamp64Second fromUnixTimestampInJodaSyntax fromUTCTimestamp fullHostName fuzzBits \
    gccMurmurHash gcd generateRandomStructure generateSnowflakeID generateULID generateUUIDv4 \
    generateUUIDv7 geoDistance geohashDecode geohashEncode geohashesInBox geoToH3 geoToS2 getMacro \
    getMaxTableNameLengthForDatabase getMergeTreeSetting getOSKernelVersion getServerPort \
    getServerSetting getSetting getSettingOrDefault getSizeOfEnumType getSubcolumn \
    getTypeSerializationStreams globalIn globalInIgnoreSet globalNotIn globalNotInIgnoreSet \
    globalNotNullIn globalNotNullInIgnoreSet globalNullIn globalNullInIgnoreSet globalVariable \
    greatCircleAngle greatCircleDistance greater greaterOrEquals greatest grouping h3CellAreaM2 \
    h3CellAreaRads2 h3Distance h3EdgeAngle h3EdgeLengthKm h3EdgeLengthM h3ExactEdgeLengthKm \
    h3ExactEdgeLengthM h3ExactEdgeLengthRads h3GetBaseCell \
    h3GetDestinationIndexFromUnidirectionalEdge h3GetFaces h3GetIndexesFromUnidirectionalEdge \
    h3GetOriginIndexFromUnidirectionalEdge h3GetPentagonIndexes h3GetRes0Indexes h3GetResolution \
    h3GetUnidirectionalEdge h3GetUnidirectionalEdgeBoundary h3GetUnidirectionalEdgesFromHexagon \
    h3HexAreaKm2 h3HexAreaM2 h3HexRing h3IndexesAreNeighbors h3IsPentagon h3IsResClassIII \
    h3IsValid h3kRing h3Line h3NumHexagons h3PointDistKm h3PointDistM h3PointDistRads \
    h3ToCenterChild h3ToChildren h3ToGeo h3ToGeoBoundary h3ToParent h3ToString \
    h3UnidirectionalEdgeIsValid halfMD5 has hasAll hasAny hasSubsequence \
    hasSubsequenceCaseInsensitive hasSubsequenceCaseInsensitiveUTF8 hasSubsequenceUTF8 hasSubstr \
    hasThreadFuzzer hasToken hasTokenCaseInsensitive hasTokenCaseInsensitiveOrNull hasTokenOrNull \
    hex hilbertDecode hilbertEncode hiveHash hop hopEnd hopStart hostName HOUR hypot icebergBucket \
    icebergHash icebergTruncate identity idnaDecode idnaEncode if ifNotFinite ifNull ignore ilike \
    in indexHint indexOf indexOfAssumeSorted INET6_ATON INET6_NTOA INET_ATON INET_NTOA inIgnoreSet \
    initcap initcapUTF8 initial_query_id initial_query_start_time initialQueryID \
    initialQueryStartTime instr intDiv intDivOrNull intDivOrZero intExp10 intExp2 intHash32 \
    intHash64 IPv4CIDRToRange IPv4NumToString IPv4NumToStringClassC IPv4StringToNum \
    IPv4StringToNumOrDefault IPv4StringToNumOrNull IPv4ToIPv6 IPv6CIDRToRange IPv6NumToString \
    IPv6StringToNum IPv6StringToNumOrDefault IPv6StringToNumOrNull isConstant isDecimalOverflow \
    isDynamicElementInSharedData isFinite isInfinite isIPAddressInRange isIPv4String isIPv6String \
    isMergeTreePartCoveredBy isNaN isNotDistinctFrom isNotNull isNull isNullable isValidJSON \
    isValidUTF8 isZeroOrNull jaroSimilarity jaroWinklerSimilarity javaHash javaHashUTF16LE joinGet \
    joinGetOrNull JSON_ARRAY_LENGTH JSON_EXISTS JSON_QUERY JSON_VALUE JSONAllPaths \
    JSONAllPathsWithTypes JSONArrayLength JSONDynamicPaths JSONDynamicPathsWithTypes JSONExtract \
    JSONExtractArrayRaw JSONExtractArrayRawCaseInsensitive JSONExtractBool \
    JSONExtractBoolCaseInsensitive JSONExtractCaseInsensitive JSONExtractFloat \
    JSONExtractFloatCaseInsensitive JSONExtractInt JSONExtractIntCaseInsensitive JSONExtractKeys \
    JSONExtractKeysAndValues JSONExtractKeysAndValuesCaseInsensitive JSONExtractKeysAndValuesRaw \
    JSONExtractKeysAndValuesRawCaseInsensitive JSONExtractKeysCaseInsensitive JSONExtractRaw \
    JSONExtractRawCaseInsensitive JSONExtractString JSONExtractStringCaseInsensitive \
    JSONExtractUInt JSONExtractUIntCaseInsensitive JSONHas JSONKey JSONLength JSONMergePatch \
    JSONSharedDataPaths JSONSharedDataPathsWithTypes JSONType jumpConsistentHash kafkaMurmurHash \
    keccak256 kostikConsistentHash kql_array_sort_asc kql_array_sort_desc L1Distance L1Norm \
    L1Normalize L2Distance L2Norm L2Normalize L2SquaredDistance L2SquaredNorm LAST_DAY lcase lcm \
    least left leftPad leftPadUTF8 leftUTF8 lemmatize length lengthUTF8 less lessOrEquals \
    levenshteinDistance levenshteinDistanceUTF8 lgamma like LinfDistance LinfNorm LinfNormalize ln \
    locate log log10 log1p log2 lowCardinalityIndices lowCardinalityKeys lower lowerUTF8 lpad \
    LpDistance LpNorm LpNormalize ltrim MACNumToString MACStringToNum MACStringToOUI makeDate \
    makeDate32 makeDateTime makeDateTime64 map MAP_FROM_ARRAYS mapAdd mapAll mapApply mapConcat \
    mapContains mapContainsKey mapContainsKeyLike mapContainsValue mapContainsValueLike mapExists \
    mapExtractKeyLike mapExtractValueLike mapFilter mapFromArrays mapFromString mapKeys \
    mapPartialReverseSort mapPartialSort mapPopulateSeries mapReverseSort mapSort mapSubtract \
    mapUpdate mapValues match materialize max2 MD4 MD5 mergeTreePartInfo metroHash64 mid \
    MILLISECOND min2 minSampleSizeContinous minSampleSizeContinuous minSampleSizeConversion minus \
    MINUTE mismatches mod modOrNull modulo moduloLegacy moduloOrNull moduloOrZero MONTH monthName \
    mortonDecode mortonEncode multiFuzzyMatchAllIndices multiFuzzyMatchAny multiFuzzyMatchAnyIndex \
    multiIf multiMatchAllIndices multiMatchAny multiMatchAnyIndex multiply multiplyDecimal \
    multiSearchAllPositions multiSearchAllPositionsCaseInsensitive \
    multiSearchAllPositionsCaseInsensitiveUTF8 multiSearchAllPositionsUTF8 multiSearchAny \
    multiSearchAnyCaseInsensitive multiSearchAnyCaseInsensitiveUTF8 multiSearchAnyUTF8 \
    multiSearchFirstIndex multiSearchFirstIndexCaseInsensitive \
    multiSearchFirstIndexCaseInsensitiveUTF8 multiSearchFirstIndexUTF8 multiSearchFirstPosition \
    multiSearchFirstPositionCaseInsensitive multiSearchFirstPositionCaseInsensitiveUTF8 \
    multiSearchFirstPositionUTF8 murmurHash2_32 murmurHash2_64 murmurHash3_128 murmurHash3_32 \
    murmurHash3_64 negate neighbor nested netloc ngramDistance ngramDistanceCaseInsensitive \
    ngramDistanceCaseInsensitiveUTF8 ngramDistanceUTF8 ngramMinHash ngramMinHashArg \
    ngramMinHashArgCaseInsensitive ngramMinHashArgCaseInsensitiveUTF8 ngramMinHashArgUTF8 \
    ngramMinHashCaseInsensitive ngramMinHashCaseInsensitiveUTF8 ngramMinHashUTF8 ngrams \
    ngramSearch ngramSearchCaseInsensitive ngramSearchCaseInsensitiveUTF8 ngramSearchUTF8 \
    ngramSimHash ngramSimHashCaseInsensitive ngramSimHashCaseInsensitiveUTF8 ngramSimHashUTF8 \
    normalizedQueryHash normalizedQueryHashKeepNames normalizeL1 normalizeL2 normalizeLinf \
    normalizeLp normalizeQuery normalizeQueryKeepNames normalizeUTF8NFC normalizeUTF8NFD \
    normalizeUTF8NFKC normalizeUTF8NFKD normL1 normL2 normL2Squared normLinf normLp not notEmpty \
    notEquals notILike notIn notInIgnoreSet notLike notNullIn notNullInIgnoreSet now now64 \
    nowInBlock nowInBlock64 nullIf nullIn nullInIgnoreSet numericIndexedVectorAllValueSum \
    numericIndexedVectorBuild numericIndexedVectorCardinality numericIndexedVectorGetValue \
    numericIndexedVectorPointwiseAdd numericIndexedVectorPointwiseDivide \
    numericIndexedVectorPointwiseEqual numericIndexedVectorPointwiseGreater \
    numericIndexedVectorPointwiseGreaterEqual numericIndexedVectorPointwiseLess \
    numericIndexedVectorPointwiseLessEqual numericIndexedVectorPointwiseMultiply \
    numericIndexedVectorPointwiseNotEqual numericIndexedVectorPointwiseSubtract \
    numericIndexedVectorShortDebugString numericIndexedVectorToMap OCTET_LENGTH or overlay \
    overlayUTF8 parseDateTime parseDateTime32BestEffort parseDateTime32BestEffortOrNull \
    parseDateTime32BestEffortOrZero parseDateTime64 parseDateTime64BestEffort \
    parseDateTime64BestEffortOrNull parseDateTime64BestEffortOrZero parseDateTime64BestEffortUS \
    parseDateTime64BestEffortUSOrNull parseDateTime64BestEffortUSOrZero \
    parseDateTime64InJodaSyntax parseDateTime64InJodaSyntaxOrNull \
    parseDateTime64InJodaSyntaxOrZero parseDateTime64OrNull parseDateTime64OrZero \
    parseDateTimeBestEffort parseDateTimeBestEffortOrNull parseDateTimeBestEffortOrZero \
    parseDateTimeBestEffortUS parseDateTimeBestEffortUSOrNull parseDateTimeBestEffortUSOrZero \
    parseDateTimeInJodaSyntax parseDateTimeInJodaSyntaxOrNull parseDateTimeInJodaSyntaxOrZero \
    parseDateTimeOrNull parseDateTimeOrZero parseReadableSize parseReadableSizeOrNull \
    parseReadableSizeOrZero parseTimeDelta partitionID path pathFull pi plus pmod pmodOrNull \
    pointInEllipses pointInPolygon polygonAreaCartesian polygonAreaSpherical \
    polygonConvexHullCartesian polygonPerimeterCartesian polygonPerimeterSpherical \
    polygonsDistanceCartesian polygonsDistanceSpherical polygonsEqualsCartesian \
    polygonsIntersectCartesian polygonsIntersectionCartesian polygonsIntersectionSpherical \
    polygonsIntersectSpherical polygonsSymDifferenceCartesian polygonsSymDifferenceSpherical \
    polygonsUnionCartesian polygonsUnionSpherical polygonsWithinCartesian polygonsWithinSpherical \
    port portRFC position positionCaseInsensitive positionCaseInsensitiveUTF8 positionUTF8 \
    positive_modulo positive_modulo_or_null positiveModulo positiveModuloOrNull pow power printf \
    proportionsZTest protocol punycodeDecode punycodeEncode QUARTER query_id queryID queryString \
    queryStringAndFragment radians rand rand32 rand64 randBernoulli randBinomial randCanonical \
    randChiSquared randConstant randExponential randFisherF randLogNormal randNegativeBinomial \
    randNormal randomFixedString randomPrintableASCII randomString randomStringUTF8 randPoisson \
    randStudentT randUniform range readWKBLineString readWKBMultiLineString readWKBMultiPolygon \
    readWKBPoint readWKBPolygon readWKTLineString readWKTMultiLineString readWKTMultiPolygon \
    readWKTPoint readWKTPolygon readWKTRing REGEXP_EXTRACT REGEXP_MATCHES REGEXP_REPLACE \
    regexpExtract regexpQuoteMeta regionHierarchy regionIn regionToArea regionToCity \
    regionToContinent regionToCountry regionToDistrict regionToName regionToPopulation \
    regionToTopContinent reinterpret reinterpretAsDate reinterpretAsDateTime \
    reinterpretAsFixedString reinterpretAsFloat32 reinterpretAsFloat64 reinterpretAsInt128 \
    reinterpretAsInt16 reinterpretAsInt256 reinterpretAsInt32 reinterpretAsInt64 reinterpretAsInt8 \
    reinterpretAsString reinterpretAsUInt128 reinterpretAsUInt16 reinterpretAsUInt256 \
    reinterpretAsUInt32 reinterpretAsUInt64 reinterpretAsUInt8 reinterpretAsUUID repeat replace \
    replaceAll replaceOne replaceRegexpAll replaceRegexpOne replicate reverse reverseUTF8 revision \
    right rightPad rightPadUTF8 rightUTF8 RIPEMD160 round roundAge roundBankers roundDown \
    roundDuration roundToExp2 rowNumberInAllBlocks rowNumberInBlock rpad rtrim runningAccumulate \
    runningConcurrency runningDifference runningDifferenceStartingWithFirstValue s2CapContains \
    s2CapUnion s2CellsIntersect s2GetNeighbors s2RectAdd s2RectContains s2RectIntersection \
    s2RectUnion s2ToGeo scalarProduct SCHEMA searchAll searchAny SECOND seriesDecomposeSTL \
    seriesOutliersDetectTukey seriesPeriodDetectFFT serverTimeZone serverUUID SHA1 SHA224 SHA256 \
    SHA384 SHA512 SHA512_256 shardCount shardNum showCertificate sigmoid sign \
    simpleJSONExtractBool simpleJSONExtractFloat simpleJSONExtractInt simpleJSONExtractRaw \
    simpleJSONExtractString simpleJSONExtractUInt simpleJSONHas sin sinh sipHash128 \
    sipHash128Keyed sipHash128Reference sipHash128ReferenceKeyed sipHash64 sipHash64Keyed \
    snowflakeIDToDateTime snowflakeIDToDateTime64 snowflakeToDateTime snowflakeToDateTime64 \
    soundex space sparseGrams sparseGramsHashes sparseGramsHashesUTF8 sparseGramsUTF8 splitByAlpha \
    splitByChar splitByNonAlpha splitByRegexp splitByString splitByWhitespace sqid sqidDecode \
    sqidEncode sqrt ST_LineFromWKB ST_MLineFromWKB ST_MPolyFromWKB ST_PointFromWKB ST_PolyFromWKB \
    startsWith startsWithUTF8 stem str_to_date str_to_map stringBytesEntropy stringBytesUniq \
    stringJaccardIndex stringJaccardIndexUTF8 stringToH3 subBitmap subDate substr substring \
    SUBSTRING_INDEX substringIndex substringIndexUTF8 substringUTF8 subtractDays subtractHours \
    subtractInterval subtractMicroseconds subtractMilliseconds subtractMinutes subtractMonths \
    subtractNanoseconds subtractQuarters subtractSeconds subtractTupleOfIntervals subtractWeeks \
    subtractYears SVG synonyms tan tanh tcpPort tgamma throwIf tid time_bucket timeDiff \
    timeSeriesFromGrid timeSeriesIdToTags timeSeriesIdToTagsGroup timeSeriesRange \
    timeSeriesStoreTags timeSeriesTagsGroupToTags timeSlot timeSlots timestamp timestamp_add \
    TIMESTAMP_DIFF timestamp_sub timestampAdd timestampDiff timestampSub timeZone timeZoneOf \
    timeZoneOffset TO_BASE64 TO_DAYS TO_UNIXTIME to_utc_timestamp toBFloat16 toBFloat16OrNull \
    toBFloat16OrZero toBool toColumnTypeName toDate toDate32 toDate32OrDefault toDate32OrNull \
    toDate32OrZero toDateOrDefault toDateOrNull toDateOrZero toDateTime toDateTime32 toDateTime64 \
    toDateTime64OrDefault toDateTime64OrNull toDateTime64OrZero toDateTimeOrDefault \
    toDateTimeOrNull toDateTimeOrZero today toDayOfMonth toDayOfWeek toDayOfYear \
    toDaysSinceYearZero toDecimal128 toDecimal128OrDefault toDecimal128OrNull toDecimal128OrZero \
    toDecimal256 toDecimal256OrDefault toDecimal256OrNull toDecimal256OrZero toDecimal32 \
    toDecimal32OrDefault toDecimal32OrNull toDecimal32OrZero toDecimal64 toDecimal64OrDefault \
    toDecimal64OrNull toDecimal64OrZero toDecimalString toFixedString toFloat32 toFloat32OrDefault \
    toFloat32OrNull toFloat32OrZero toFloat64 toFloat64OrDefault toFloat64OrNull toFloat64OrZero \
    toHour toInt128 toInt128OrDefault toInt128OrNull toInt128OrZero toInt16 toInt16OrDefault \
    toInt16OrNull toInt16OrZero toInt256 toInt256OrDefault toInt256OrNull toInt256OrZero toInt32 \
    toInt32OrDefault toInt32OrNull toInt32OrZero toInt64 toInt64OrDefault toInt64OrNull \
    toInt64OrZero toInt8 toInt8OrDefault toInt8OrNull toInt8OrZero toInterval toIntervalDay \
    toIntervalHour toIntervalMicrosecond toIntervalMillisecond toIntervalMinute toIntervalMonth \
    toIntervalNanosecond toIntervalQuarter toIntervalSecond toIntervalWeek toIntervalYear toIPv4 \
    toIPv4OrDefault toIPv4OrNull toIPv4OrZero toIPv6 toIPv6OrDefault toIPv6OrNull toIPv6OrZero \
    toISOWeek toISOYear toJSONString tokens toLastDayOfMonth toLastDayOfWeek toLowCardinality \
    toMillisecond toMinute toModifiedJulianDay toModifiedJulianDayOrNull toMonday toMonth \
    toMonthNumSinceEpoch toNullable topLevelDomain topLevelDomainRFC toQuarter toRelativeDayNum \
    toRelativeHourNum toRelativeMinuteNum toRelativeMonthNum toRelativeQuarterNum \
    toRelativeSecondNum toRelativeWeekNum toRelativeYearNum toSecond toStartOfDay \
    toStartOfFifteenMinutes toStartOfFiveMinute toStartOfFiveMinutes toStartOfHour \
    toStartOfInterval toStartOfISOYear toStartOfMicrosecond toStartOfMillisecond toStartOfMinute \
    toStartOfMonth toStartOfNanosecond toStartOfQuarter toStartOfSecond toStartOfTenMinutes \
    toStartOfWeek toStartOfYear toString toStringCutToZero toTime toTime64 toTime64OrNull \
    toTime64OrZero toTimeOrNull toTimeOrZero toTimeWithFixedDate toTimeZone toTypeName toUInt128 \
    toUInt128OrDefault toUInt128OrNull toUInt128OrZero toUInt16 toUInt16OrDefault toUInt16OrNull \
    toUInt16OrZero toUInt256 toUInt256OrDefault toUInt256OrNull toUInt256OrZero toUInt32 \
    toUInt32OrDefault toUInt32OrNull toUInt32OrZero toUInt64 toUInt64OrDefault toUInt64OrNull \
    toUInt64OrZero toUInt8 toUInt8OrDefault toUInt8OrNull toUInt8OrZero toUnixTimestamp \
    toUnixTimestamp64Micro toUnixTimestamp64Milli toUnixTimestamp64Nano toUnixTimestamp64Second \
    toUTCTimestamp toUUID toUUIDOrDefault toUUIDOrNull toUUIDOrZero toValidUTF8 toWeek toYear \
    toYearNumSinceEpoch toYearWeek toYYYYMM toYYYYMMDD toYYYYMMDDhhmmss transactionID \
    transactionLatestSnapshot transactionOldestSnapshot transform translate translateUTF8 trim \
    trimBoth trimLeft trimRight trunc truncate tryBase32Decode tryBase58Decode tryBase64Decode \
    tryBase64URLDecode tryDecrypt tryIdnaEncode tryPunycodeDecode tumble tumbleEnd tumbleStart \
    tuple tupleConcat tupleDivide tupleDivideByNumber tupleElement tupleHammingDistance \
    tupleIntDiv tupleIntDivByNumber tupleIntDivOrZero tupleIntDivOrZeroByNumber tupleMinus \
    tupleModulo tupleModuloByNumber tupleMultiply tupleMultiplyByNumber tupleNames tupleNegate \
    tuplePlus tupleToNameValuePairs ucase ULIDStringToDateTime unbin unhex uniqThetaIntersect \
    uniqThetaNot uniqThetaUnion upper upperUTF8 uptime URLHash URLHierarchy URLPathHierarchy user \
    UTC_timestamp UTCTimestamp UUIDNumToString UUIDStringToNum UUIDToNum UUIDv7ToDateTime \
    validateNestedArraySizes variantElement variantType vectorDifference vectorSum version \
    visibleWidth visitParamExtractBool visitParamExtractFloat visitParamExtractInt \
    visitParamExtractRaw visitParamExtractString visitParamExtractUInt visitParamHas week \
    width_bucket widthBucket windowID wkb wkt wordShingleMinHash wordShingleMinHashArg \
    wordShingleMinHashArgCaseInsensitive wordShingleMinHashArgCaseInsensitiveUTF8 \
    wordShingleMinHashArgUTF8 wordShingleMinHashCaseInsensitive \
    wordShingleMinHashCaseInsensitiveUTF8 wordShingleMinHashUTF8 wordShingleSimHash \
    wordShingleSimHashCaseInsensitive wordShingleSimHashCaseInsensitiveUTF8 wordShingleSimHashUTF8 \
    wyHash64 xor xxh3 xxHash32 xxHash64 yandexConsistentHash YEAR yearweek yesterday \
    YYYYMMDDhhmmssToDateTime YYYYMMDDhhmmssToDateTime64 YYYYMMDDToDate YYYYMMDDToDate32 \
    zookeeperSessionUptime";

/// Aggregate and window functions, which also take the suffixes in [`COMBINATORS`].
pub(super) const AGGREGATE_FUNCTIONS: &str = "\
    analysisOfVariance anova any any_respect_nulls any_value any_value_respect_nulls anyHeavy \
    anyLast anyLast_respect_nulls anyLastRespectNulls anyRespectNulls anyValueRespectNulls \
    approx_top_count approx_top_k approx_top_sum argMax argMin array_agg array_concat_agg avg \
    avgWeighted BIT_AND BIT_OR BIT_XOR boundingRatio categoricalInformationValue contingency corr \
    corrMatrix corrStable count COVAR_POP COVAR_SAMP covarPop covarPopMatrix covarPopStable \
    covarSamp covarSampMatrix covarSampStable cramersV cramersVBiasCorrected deltaSum \
    deltaSumTimestamp dense_rank denseRank distinctDynamicTypes distinctJSONPaths \
    distinctJSONPathsAndTypes entropy estimateCompressionRatio exponentialMovingAverage \
    exponentialTimeDecayedAvg exponentialTimeDecayedCount exponentialTimeDecayedMax \
    exponentialTimeDecayedSum first_value first_value_respect_nulls firstValueRespectNulls \
    flameGraph group_concat groupArray groupArrayInsertAt groupArrayIntersect groupArrayLast \
    groupArrayMovingAvg groupArrayMovingSum groupArraySample groupArraySorted groupBitAnd \
    groupBitmap groupBitmapAnd groupBitmapOr groupBitmapXor groupBitOr groupBitXor groupConcat \
    groupNumericIndexedVector groupUniqArray histogram intervalLengthSum kolmogorovSmirnovTest \
    kurtPop kurtSamp lag lagInFrame largestTriangleThreeBuckets last_value \
    last_value_respect_nulls lastValueRespectNulls lead leadInFrame lttb mannWhitneyUTest max \
    maxIntersections maxIntersectionsPosition maxMappedArrays meanZTest median medianBFloat16 \
    medianBFloat16Weighted medianDD medianDeterministic medianExact medianExactHigh medianExactLow \
    medianExactWeighted medianExactWeightedInterpolated medianGK medianInterpolatedWeighted \
    medianTDigest medianTDigestWeighted medianTiming medianTimingWeighted min minMappedArrays \
    nonNegativeDerivative nothing nothingNull nothingUInt64 nth_value ntile percent_rank \
    percentRank quantile quantileBFloat16 quantileBFloat16Weighted quantileDD \
    quantileDeterministic quantileExact quantileExactExclusive quantileExactHigh \
    quantileExactInclusive quantileExactLow quantileExactWeighted \
    quantileExactWeightedInterpolated quantileGK quantileInterpolatedWeighted quantiles \
    quantilesBFloat16 quantilesBFloat16Weighted quantilesDD quantilesDeterministic quantilesExact \
    quantilesExactExclusive quantilesExactHigh quantilesExactInclusive quantilesExactLow \
    quantilesExactWeighted quantilesExactWeightedInterpolated quantilesGK \
    quantilesInterpolatedWeighted quantilesTDigest quantilesTDigestWeighted quantilesTiming \
    quantilesTimingWeighted quantileTDigest quantileTDigestWeighted quantileTiming \
    quantileTimingWeighted rank rankCorr retention row_number sequenceCount sequenceMatch \
    sequenceMatchEvents sequenceNextNode simpleLinearRegression singleValueOrNull skewPop skewSamp \
    sparkBar STD STDDEV_POP STDDEV_SAMP stddevPop stddevPopStable stddevSamp stddevSampStable \
    stochasticLinearRegression stochasticLogisticRegression studentTTest sum sumCount sumKahan \
    sumMapFiltered sumMapFilteredWithOverflow sumMappedArrays sumMapWithOverflow sumWithOverflow \
    theilsU timeSeriesDeltaToGrid timeSeriesDerivToGrid timeSeriesGroupArray \
    timeSeriesInstantDeltaToGrid timeSeriesInstantRateToGrid timeSeriesLastToGrid \
    timeSeriesLastTwoSamples timeSeriesPredictLinearToGrid timeSeriesRateToGrid \
    timeSeriesResampleToGridWithStaleness topK topKWeighted uniq uniqCombined uniqCombined64 \
    uniqExact uniqHLL12 uniqTheta uniqUpTo VAR_POP VAR_SAMP varPop varPopStable varSamp \
    varSampStable welchTTest windowFunnel";

pub(super) const COMBINATORS: &str = "\
    ArgMax ArgMin Array Distinct ForEach If Map Merge OrDefault OrNull Resample SimpleState State";
