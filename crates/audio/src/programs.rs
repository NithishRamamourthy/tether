//! Recording what the programs play, before it reaches a device.
//!
//! Recording the output device has two traps. Many devices leave their volume to Windows, and
//! then the recording is as quiet as this machine is, down to nothing. And programs can play to
//! another device than the usual one. Here neither matters.

use std::mem::{ManuallyDrop, size_of};
use std::sync::mpsc::{Sender, channel};
use std::time::Duration;
use windows::Win32::Foundation::E_FAIL;
use windows::Win32::Media::Audio::*;
use windows::Win32::System::Com::StructuredStorage::*;
use windows::Win32::System::Com::{BLOB, IAgileObject, IAgileObject_Impl};
use windows::Win32::System::Variant::VT_BLOB;
use windows::core::{Error, HRESULT, IUnknown, Interface, Ref, Result, implement};

const PATIENCE: Duration = Duration::from_secs(3);

#[implement(IActivateAudioInterfaceCompletionHandler, IAgileObject)]
struct Done(Sender<()>);

impl IActivateAudioInterfaceCompletionHandler_Impl for Done_Impl {
    fn ActivateCompleted(&self, _: Ref<IActivateAudioInterfaceAsyncOperation>) -> Result<()> {
        // Nobody listens any more if it took too long.
        let _ = self.0.send(());
        Ok(())
    }
}

impl IAgileObject_Impl for Done_Impl {}

/// Everything except the sound of this process and of those that it started. Windows 10 before
/// version 2004 cannot do this.
pub fn open() -> Result<IAudioClient> {
    let mut wanted = AUDIOCLIENT_ACTIVATION_PARAMS {
        ActivationType: AUDIOCLIENT_ACTIVATION_TYPE_PROCESS_LOOPBACK,
        Anonymous: AUDIOCLIENT_ACTIVATION_PARAMS_0 {
            ProcessLoopbackParams: AUDIOCLIENT_PROCESS_LOOPBACK_PARAMS {
                TargetProcessId: std::process::id(),
                ProcessLoopbackMode: PROCESS_LOOPBACK_MODE_EXCLUDE_TARGET_PROCESS_TREE,
            },
        },
    };
    // It points at our own structure, which Windows must not free.
    let parameters = ManuallyDrop::new(PROPVARIANT {
        Anonymous: PROPVARIANT_0 {
            Anonymous: ManuallyDrop::new(PROPVARIANT_0_0 {
                vt: VT_BLOB,
                Anonymous: PROPVARIANT_0_0_0 {
                    blob: BLOB {
                        cbSize: size_of::<AUDIOCLIENT_ACTIVATION_PARAMS>() as u32,
                        pBlobData: (&raw mut wanted).cast(),
                    },
                },
                ..Default::default()
            }),
        },
    });
    let (done, wait) = channel();
    let handler: IActivateAudioInterfaceCompletionHandler = Done(done).into();
    // SAFETY: the parameters outlive the call, which copies them, and the locals are valid.
    unsafe {
        let operation = ActivateAudioInterfaceAsync(
            VIRTUAL_AUDIO_DEVICE_PROCESS_LOOPBACK,
            &IAudioClient::IID,
            Some(&*parameters),
            &handler,
        )?;
        wait.recv_timeout(PATIENCE)
            .map_err(|_| Error::from_hresult(E_FAIL))?;
        let (mut result, mut client) = (HRESULT(0), None::<IUnknown>);
        operation.GetActivateResult(&mut result, &mut client)?;
        result.ok()?;
        client.ok_or_else(|| Error::from_hresult(E_FAIL))?.cast()
    }
}
