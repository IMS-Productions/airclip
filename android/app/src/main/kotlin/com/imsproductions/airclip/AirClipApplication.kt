package com.imsproductions.airclip

import android.app.Application
import androidx.lifecycle.DefaultLifecycleObserver
import androidx.lifecycle.LifecycleOwner
import androidx.lifecycle.ProcessLifecycleOwner

class AirClipApplication : Application() {
	lateinit var model: AppModel
		private set

	override fun onCreate() {
		super.onCreate()
		model = AppModel(this)
		ProcessLifecycleOwner.get().lifecycle.addObserver(object : DefaultLifecycleObserver {
			override fun onStart(owner: LifecycleOwner) = model.setForeground(true)

			override fun onStop(owner: LifecycleOwner) = model.setForeground(false)
		})
		model.launch()
	}
}
