//! Explicit admission of a native camera writer.

use super::*;

impl LinuxCameraAdapter {
    pub(super) fn start_run(
        &mut self,
        intent: &CameraUseIntent,
        screen_origin: Instant,
    ) -> Result<()> {
        if self.active.is_some() {
            return Err(error(
                "start Linux camera",
                "another native camera run is active",
            ));
        }
        self.observations.clear();
        self.device_lost = false;
        let request = intent.request();
        let node = selected(&request.device_id)?.ok_or_else(|| {
            error(
                "start Linux camera",
                "the selected camera was disconnected or replaced",
            )
        })?;
        let missing = unsafe { sxc_linux_camera_missing_plugin() };
        if !missing.is_null() {
            let name = unsafe { CStr::from_ptr(missing) }.to_string_lossy();
            return Err(error(
                "start Linux camera",
                &format!("required GStreamer plugin {name} is unavailable"),
            ));
        }
        let selected_node = CString::new(node.node.as_os_str().as_bytes())
            .map_err(|_| error("start Linux camera", "selected device path contains NUL"))?;
        let capture = self.capture.capture_dir()?;
        capture.ensure_plain_child(c"camera")?;
        let writer = capture.nameless_writable_stage()?;
        let stage_name = CString::new(format!("/proc/self/fd/{}", writer.as_raw_fd()))
            .expect("numeric descriptor path has no NUL");
        let pause_context = self
            .pause_gate
            .clone()
            .map(|gate| pause::PauseContext::new(gate, screen_origin))
            .transpose()?;
        let mut reason = [0_i8; 256];
        let pointer = unsafe {
            sxc_linux_camera_start_gated(
                selected_node.as_ptr(),
                node.rdev,
                node.node_inode,
                stage_name.as_ptr(),
                reason.as_mut_ptr(),
                reason.len() as u32,
                pause_context
                    .as_ref()
                    .map(|_| pause::map_frame as unsafe extern "C" fn(_, _, _) -> _),
                pause_context
                    .as_ref()
                    .map(|_| pause::accepted_encoded_frame as unsafe extern "C" fn(_, _) -> _),
                i32::from(self.replacement_start),
                pause_context
                    .as_ref()
                    .map_or(std::ptr::null_mut(), |context| {
                        (&**context as *const pause::PauseContext).cast_mut().cast()
                    }),
            )
        };
        let pointer = match NonNull::new(pointer) {
            Some(pointer) => pointer,
            None => {
                let diagnosis = unsafe { CStr::from_ptr(reason.as_ptr()) }.to_string_lossy();
                self.refusal = refusal_for(&node, &diagnosis);
                return Err(error(
                    "start Linux camera",
                    reason_kind(&diagnosis).detail(),
                ));
            }
        };
        let mut run = NativeRun {
            pointer,
            writer: Some(writer),
            gst_clock_ns: 0,
            clock_anchor: None,
            screen_origin,
            pause_context,
            pause_generation: 0,
            pause_requested: self.replacement_start,
        };
        // The source's prepare-format callback validates the actual opened fd.
        // Re-resolve C1's opaque identity after that open to reject a replacement
        // during GStreamer's transition into PLAYING.
        let first = unsafe { sxc_linux_camera_first(run.ptr(), FIRST_FRAME_MS) };
        if first != 0 {
            let diagnosis = run.diagnosis();
            let _ = run.retire();
            if first == 1 {
                self.refusal = Some((
                    node.id.clone(),
                    CameraReadiness::NoFrame {
                        device: public_device(&node),
                        detail: "The selected Linux camera opened but delivered no native frame within two seconds.".into(),
                    },
                ));
            } else {
                self.refusal = refusal_for(&node, &diagnosis);
            }
            return Err(error(
                "start Linux camera",
                reason_kind(&diagnosis).detail(),
            ));
        }
        let after = selected(&request.device_id)?;
        if after.as_ref() != Some(&node) {
            let _ = run.retire();
            return Err(error(
                "start Linux camera",
                "selected camera identity changed while opening",
            ));
        }
        let mut gst_ns = 0;
        let mut mono_ns = 0;
        if unsafe { sxc_linux_camera_clock_pair(run.ptr(), &mut gst_ns, &mut mono_ns) } != 0 {
            let _ = run.retire();
            return Err(error(
                "start Linux camera",
                "native monotonic clock calibration failed",
            ));
        }
        run.gst_clock_ns = gst_ns;
        run.clock_anchor = Some(monotonic_instant(mono_ns)?);
        self.refusal = None;
        self.active = Some(run);
        Ok(())
    }
}
