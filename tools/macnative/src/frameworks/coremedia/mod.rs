//! CoreMedia: CMTime, CMBlockBuffer, CMFormatDescription, CMSampleBuffer, CMClock/CMTimebase,
//! CMSimpleQueue, CM attachments.

#![allow(non_snake_case, dead_code)]

pub mod block;
pub mod clock;
pub mod cv;
pub mod format;
pub mod obj;
pub mod sample;
pub mod time;

fn fp(f: *const ()) -> u64 {
    f as u64
}

pub fn resolve(name: &str) -> Option<u64> {
    let n = name.strip_prefix('_').unwrap_or(name);
    if !(n.starts_with("CM") || n.starts_with("kCM")) {
        return None;
    }
    time::constant(n).or_else(|| format::constant(n)).or_else(|| sample::constant(n)).or_else(|| clock::constant(n)).or_else(|| lookup(n))
}

fn lookup(n: &str) -> Option<u64> {
    use block::*;
    use clock::*;
    use format::*;
    use obj::*;
    use sample::*;
    use time::*;
    Some(match n {
        "CMTimeMake" => fp(CMTimeMake as *const ()),
        "CMTimeMakeWithEpoch" => fp(CMTimeMakeWithEpoch as *const ()),
        "CMTimeMakeWithSeconds" => fp(CMTimeMakeWithSeconds as *const ()),
        "CMTimeGetSeconds" => fp(CMTimeGetSeconds as *const ()),
        "CMTimeAdd" => fp(CMTimeAdd as *const ()),
        "CMTimeSubtract" => fp(CMTimeSubtract as *const ()),
        "CMTimeMultiply" => fp(CMTimeMultiply as *const ()),
        "CMTimeMultiplyByFloat64" => fp(CMTimeMultiplyByFloat64 as *const ()),
        "CMTimeMultiplyByRatio" => fp(CMTimeMultiplyByRatio as *const ()),
        "CMTimeCompare" => fp(CMTimeCompare as *const ()),
        "CMTimeMinimum" => fp(CMTimeMinimum as *const ()),
        "CMTimeMaximum" => fp(CMTimeMaximum as *const ()),
        "CMTimeAbsoluteValue" => fp(CMTimeAbsoluteValue as *const ()),
        "CMTimeConvertScale" => fp(CMTimeConvertScale as *const ()),
        "CMTimeCopyDescription" => fp(CMTimeCopyDescription as *const ()),
        "CMTimeShow" => fp(CMTimeShow as *const ()),
        "CMTimeCopyAsDictionary" => fp(CMTimeCopyAsDictionary as *const ()),
        "CMTimeMakeFromDictionary" => fp(CMTimeMakeFromDictionary as *const ()),
        "CMTimeFoldIntoRange" => fp(CMTimeFoldIntoRange as *const ()),
        "CMTimeRangeMake" => fp(CMTimeRangeMake as *const ()),
        "CMTimeRangeGetEnd" => fp(CMTimeRangeGetEnd as *const ()),
        "CMTimeRangeFromTimeToTime" => fp(CMTimeRangeFromTimeToTime as *const ()),
        "CMTimeRangeContainsTime" => fp(CMTimeRangeContainsTime as *const ()),
        "CMTimeRangeContainsTimeRange" => fp(CMTimeRangeContainsTimeRange as *const ()),
        "CMTimeRangeEqual" => fp(CMTimeRangeEqual as *const ()),
        "CMTimeRangeGetUnion" => fp(CMTimeRangeGetUnion as *const ()),
        "CMTimeRangeGetIntersection" => fp(CMTimeRangeGetIntersection as *const ()),
        "CMTimeMapTimeFromRangeToRange" => fp(CMTimeMapTimeFromRangeToRange as *const ()),
        "CMTimeRangeCopyDescription" => fp(CMTimeRangeCopyDescription as *const ()),
        "CMTimeRangeShow" => fp(CMTimeRangeShow as *const ()),
        // block buffer
        "CMBlockBufferGetTypeID" => fp(CMBlockBufferGetTypeID as *const ()),
        "CMBlockBufferCreateEmpty" => fp(CMBlockBufferCreateEmpty as *const ()),
        "CMBlockBufferCreateWithMemoryBlock" => fp(CMBlockBufferCreateWithMemoryBlock as *const ()),
        "CMBlockBufferAppendMemoryBlock" => fp(CMBlockBufferAppendMemoryBlock as *const ()),
        "CMBlockBufferAppendBufferReference" => fp(CMBlockBufferAppendBufferReference as *const ()),
        "CMBlockBufferCreateWithBufferReference" => fp(CMBlockBufferCreateWithBufferReference as *const ()),
        "CMBlockBufferCreateContiguous" => fp(CMBlockBufferCreateContiguous as *const ()),
        "CMBlockBufferGetDataLength" => fp(CMBlockBufferGetDataLength as *const ()),
        "CMBlockBufferIsEmpty" => fp(CMBlockBufferIsEmpty as *const ()),
        "CMBlockBufferIsRangeContiguous" => fp(CMBlockBufferIsRangeContiguous as *const ()),
        "CMBlockBufferAssureBlockMemory" => fp(CMBlockBufferAssureBlockMemory as *const ()),
        "CMBlockBufferGetDataPointer" => fp(CMBlockBufferGetDataPointer as *const ()),
        "CMBlockBufferAccessDataBytes" => fp(CMBlockBufferAccessDataBytes as *const ()),
        "CMBlockBufferCopyDataBytes" => fp(CMBlockBufferCopyDataBytes as *const ()),
        "CMBlockBufferReplaceDataBytes" => fp(CMBlockBufferReplaceDataBytes as *const ()),
        "CMBlockBufferFillDataBytes" => fp(CMBlockBufferFillDataBytes as *const ()),
        // format descriptions
        "CMFormatDescriptionGetTypeID" => fp(CMFormatDescriptionGetTypeID as *const ()),
        "CMFormatDescriptionGetMediaType" => fp(CMFormatDescriptionGetMediaType as *const ()),
        "CMFormatDescriptionGetMediaSubType" => fp(CMFormatDescriptionGetMediaSubType as *const ()),
        "CMFormatDescriptionGetExtensions" => fp(CMFormatDescriptionGetExtensions as *const ()),
        "CMFormatDescriptionGetExtension" => fp(CMFormatDescriptionGetExtension as *const ()),
        "CMFormatDescriptionEqual" => fp(CMFormatDescriptionEqual as *const ()),
        "CMFormatDescriptionCreate" => fp(CMFormatDescriptionCreate as *const ()),
        "CMAudioFormatDescriptionCreate" => fp(CMAudioFormatDescriptionCreate as *const ()),
        "CMAudioFormatDescriptionGetStreamBasicDescription" => fp(CMAudioFormatDescriptionGetStreamBasicDescription as *const ()),
        "CMAudioFormatDescriptionGetMagicCookie" => fp(CMAudioFormatDescriptionGetMagicCookie as *const ()),
        "CMAudioFormatDescriptionGetChannelLayout" => fp(CMAudioFormatDescriptionGetChannelLayout as *const ()),
        "CMVideoFormatDescriptionCreate" => fp(CMVideoFormatDescriptionCreate as *const ()),
        "CMVideoFormatDescriptionCreateForImageBuffer" => fp(CMVideoFormatDescriptionCreateForImageBuffer as *const ()),
        "CMVideoFormatDescriptionMatchesImageBuffer" => fp(CMVideoFormatDescriptionMatchesImageBuffer as *const ()),
        "CMVideoFormatDescriptionCreateFromH264ParameterSets" => fp(CMVideoFormatDescriptionCreateFromH264ParameterSets as *const ()),
        "CMVideoFormatDescriptionCreateFromHEVCParameterSets" => fp(CMVideoFormatDescriptionCreateFromHEVCParameterSets as *const ()),
        "CMVideoFormatDescriptionGetH264ParameterSetAtIndex" => fp(CMVideoFormatDescriptionGetH264ParameterSetAtIndex as *const ()),
        "CMVideoFormatDescriptionGetHEVCParameterSetAtIndex" => fp(CMVideoFormatDescriptionGetHEVCParameterSetAtIndex as *const ()),
        "CMVideoFormatDescriptionGetDimensions" => fp(CMVideoFormatDescriptionGetDimensions as *const ()),
        "CMVideoFormatDescriptionGetPresentationDimensions" => fp(CMVideoFormatDescriptionGetPresentationDimensions as *const ()),
        "CMVideoFormatDescriptionGetCodecType" => fp(CMVideoFormatDescriptionGetCodecType as *const ()),
        // sample buffers
        "CMSampleBufferCreate" => fp(CMSampleBufferCreate as *const ()),
        "CMSampleBufferCreateReady" => fp(CMSampleBufferCreateReady as *const ()),
        "CMSampleBufferCreateForImageBuffer" => fp(CMSampleBufferCreateForImageBuffer as *const ()),
        "CMSampleBufferCreateReadyWithImageBuffer" => fp(CMSampleBufferCreateReadyWithImageBuffer as *const ()),
        "CMSampleBufferCreateCopy" => fp(CMSampleBufferCreateCopy as *const ()),
        "CMSampleBufferCreateCopyWithNewTiming" => fp(CMSampleBufferCreateCopyWithNewTiming as *const ()),
        "CMSampleBufferGetTypeID" => fp(CMSampleBufferGetTypeID as *const ()),
        "CMSampleBufferGetDataBuffer" => fp(CMSampleBufferGetDataBuffer as *const ()),
        "CMSampleBufferSetDataBuffer" => fp(CMSampleBufferSetDataBuffer as *const ()),
        "CMSampleBufferGetImageBuffer" => fp(CMSampleBufferGetImageBuffer as *const ()),
        "CMSampleBufferGetFormatDescription" => fp(CMSampleBufferGetFormatDescription as *const ()),
        "CMSampleBufferGetNumSamples" => fp(CMSampleBufferGetNumSamples as *const ()),
        "CMSampleBufferDataIsReady" => fp(CMSampleBufferDataIsReady as *const ()),
        "CMSampleBufferSetDataReady" => fp(CMSampleBufferSetDataReady as *const ()),
        "CMSampleBufferMakeDataReady" => fp(CMSampleBufferMakeDataReady as *const ()),
        "CMSampleBufferIsValid" => fp(CMSampleBufferIsValid as *const ()),
        "CMSampleBufferInvalidate" => fp(CMSampleBufferInvalidate as *const ()),
        "CMSampleBufferGetTotalSampleSize" => fp(CMSampleBufferGetTotalSampleSize as *const ()),
        "CMSampleBufferGetSampleSize" => fp(CMSampleBufferGetSampleSize as *const ()),
        "CMSampleBufferGetSampleSizeArray" => fp(CMSampleBufferGetSampleSizeArray as *const ()),
        "CMSampleBufferGetPresentationTimeStamp" => fp(CMSampleBufferGetPresentationTimeStamp as *const ()),
        "CMSampleBufferGetDecodeTimeStamp" => fp(CMSampleBufferGetDecodeTimeStamp as *const ()),
        "CMSampleBufferGetDuration" => fp(CMSampleBufferGetDuration as *const ()),
        "CMSampleBufferGetOutputPresentationTimeStamp" => fp(CMSampleBufferGetOutputPresentationTimeStamp as *const ()),
        "CMSampleBufferSetOutputPresentationTimeStamp" => fp(CMSampleBufferSetOutputPresentationTimeStamp as *const ()),
        "CMSampleBufferGetOutputDuration" => fp(CMSampleBufferGetOutputDuration as *const ()),
        "CMSampleBufferGetSampleTimingInfo" => fp(CMSampleBufferGetSampleTimingInfo as *const ()),
        "CMSampleBufferGetNumSampleTimingEntries" => fp(CMSampleBufferGetNumSampleTimingEntries as *const ()),
        "CMSampleBufferGetSampleTimingInfoArray" => fp(CMSampleBufferGetSampleTimingInfoArray as *const ()),
        "CMSampleBufferGetSampleAttachmentsArray" => fp(CMSampleBufferGetSampleAttachmentsArray as *const ()),
        "CMSampleBufferGetAudioBufferListWithRetainedBlockBuffer" => fp(CMSampleBufferGetAudioBufferListWithRetainedBlockBuffer as *const ()),
        "CMSampleBufferCopyPCMDataIntoAudioBufferList" => fp(CMSampleBufferCopyPCMDataIntoAudioBufferList as *const ()),
        // clock / timebase / queue
        "CMClockGetHostTimeClock" => fp(CMClockGetHostTimeClock as *const ()),
        "CMClockGetTypeID" => fp(CMClockGetTypeID as *const ()),
        "CMClockGetTime" => fp(CMClockGetTime as *const ()),
        "CMClockGetAnchorTime" => fp(CMClockGetAnchorTime as *const ()),
        "CMClockConvertHostTimeToSystemUnits" => fp(CMClockConvertHostTimeToSystemUnits as *const ()),
        "CMClockMakeHostTimeFromSystemUnits" => fp(CMClockMakeHostTimeFromSystemUnits as *const ()),
        "CMTimebaseCreateWithSourceClock" => fp(CMTimebaseCreateWithSourceClock as *const ()),
        "CMTimebaseCreateWithSourceTimebase" => fp(CMTimebaseCreateWithSourceTimebase as *const ()),
        "CMTimebaseGetTypeID" => fp(CMTimebaseGetTypeID as *const ()),
        "CMTimebaseGetTime" => fp(CMTimebaseGetTime as *const ()),
        "CMTimebaseGetTimeWithTimeScale" => fp(CMTimebaseGetTimeWithTimeScale as *const ()),
        "CMTimebaseSetTime" => fp(CMTimebaseSetTime as *const ()),
        "CMTimebaseSetRate" => fp(CMTimebaseSetRate as *const ()),
        "CMTimebaseGetRate" => fp(CMTimebaseGetRate as *const ()),
        // memory pool
        "CMMemoryPoolGetTypeID" => fp(CMMemoryPoolGetTypeID as *const ()),
        "CMMemoryPoolCreate" => fp(CMMemoryPoolCreate as *const ()),
        "CMMemoryPoolGetAllocator" => fp(CMMemoryPoolGetAllocator as *const ()),
        "CMMemoryPoolFlush" => fp(CMMemoryPoolFlush as *const ()),
        "CMMemoryPoolInvalidate" => fp(CMMemoryPoolInvalidate as *const ()),
        "CMTimebaseGetEffectiveRate" => fp(CMTimebaseGetEffectiveRate as *const ()),
        "CMTimebaseSetAnchorTime" => fp(CMTimebaseSetAnchorTime as *const ()),
        "CMTimebaseSetRateAndAnchorTime" => fp(CMTimebaseSetRateAndAnchorTime as *const ()),
        "CMTimebaseGetAnchorTime" => fp(CMTimebaseGetAnchorTime as *const ()),
        "CMTimebaseCopySourceClock" | "CMTimebaseGetSourceClock" => fp(CMTimebaseCopySourceClock as *const ()),
        "CMTimebaseCopySourceTimebase" | "CMTimebaseGetSourceTimebase" => fp(CMTimebaseCopySourceTimebase as *const ()),
        "CMTimebaseCopyMasterClock" | "CMTimebaseGetMasterClock" => fp(CMTimebaseCopyMasterClock as *const ()),
        "CMTimebaseCopyMaster" | "CMTimebaseGetMaster" => fp(CMTimebaseCopyMaster as *const ()),
        "CMSimpleQueueGetTypeID" => fp(CMSimpleQueueGetTypeID as *const ()),
        "CMSimpleQueueCreate" => fp(CMSimpleQueueCreate as *const ()),
        "CMSimpleQueueEnqueue" => fp(CMSimpleQueueEnqueue as *const ()),
        "CMSimpleQueueDequeue" => fp(CMSimpleQueueDequeue as *const ()),
        "CMSimpleQueueGetHead" => fp(CMSimpleQueueGetHead as *const ()),
        "CMSimpleQueueReset" => fp(CMSimpleQueueReset as *const ()),
        "CMSimpleQueueGetCapacity" => fp(CMSimpleQueueGetCapacity as *const ()),
        "CMSimpleQueueGetCount" => fp(CMSimpleQueueGetCount as *const ()),
        "CMSimpleQueueGetFullness" => fp(CMSimpleQueueGetFullness as *const ()),
        // attachments
        "CMSetAttachment" => fp(CMSetAttachment as *const ()),
        "CMGetAttachment" => fp(CMGetAttachment as *const ()),
        "CMRemoveAttachment" => fp(CMRemoveAttachment as *const ()),
        "CMRemoveAllAttachments" => fp(CMRemoveAllAttachments as *const ()),
        "CMCopyDictionaryOfAttachments" => fp(CMCopyDictionaryOfAttachments as *const ()),
        "CMSetAttachments" => fp(CMSetAttachments as *const ()),
        "CMPropagateAttachments" => fp(CMPropagateAttachments as *const ()),
        _ => return None,
    })
}
